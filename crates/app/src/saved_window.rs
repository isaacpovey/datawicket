use std::{collections::BTreeSet, time::Duration};

use datawicket_core::connection::FolderId;
use datawicket_store::{Setting, SettingKey, Settings, StoreError};
use gpui::{App, Bounds, Pixels, WindowBounds};
use serde::{Deserialize, Serialize};
use tokio::{
    sync::{mpsc, watch},
    time::sleep,
};
use tokio_util::sync::CancellationToken;

use crate::{
    bridge::Bridge,
    error::AppError,
    quitting::Saving,
    shell::{Panel, SavedLayout, Visibility},
};

const KEY: SettingKey = SettingKey("window");
/// Dragging a window or a divider changes the layout many times a second.
const PAUSE: Duration = Duration::from_millis(250);

/// The layout without the tabs, which are saved one by one.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct SavedWindow {
    frame: Option<Frame>,
    display: Option<String>,
    sidebar: SavedPanel,
    details: SavedPanel,
    active_tab: usize,
    collapsed_folders: BTreeSet<FolderId>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Frame {
    Windowed(Bounds<Pixels>),
    Maximized(Bounds<Pixels>),
    Fullscreen(Bounds<Pixels>),
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
struct SavedPanel {
    width: Pixels,
    is_shown: bool,
}

/// The layout as it was at the last quit, with no tabs. The default when there is none yet.
pub async fn load(settings: &Settings) -> Result<SavedLayout, StoreError> {
    let saved = settings.load::<SavedWindow>(KEY).await?;
    Ok(saved.map(SavedLayout::from).unwrap_or_default())
}

/// Saves every change until the app quits.
pub fn save_changes(
    (settings, layout): (Settings, watch::Receiver<SavedLayout>),
    bridge: &Bridge,
    cx: &App,
) -> Saving {
    Saving::start(
        |finish, failures| WindowSaver::new((settings, layout), (finish, failures)).run(),
        AppError::WindowNotSaved,
        (bridge, cx),
    )
}

struct WindowSaver {
    settings: Settings,
    layout: watch::Receiver<SavedLayout>,
    saved: SavedWindow,
    /// Saves what is left and ends.
    finish: CancellationToken,
    failures: mpsc::Sender<StoreError>,
}

impl WindowSaver {
    /// The layout as it is now counts as saved. Any later one does not.
    fn new(
        (settings, layout): (Settings, watch::Receiver<SavedLayout>),
        (finish, failures): (CancellationToken, mpsc::Sender<StoreError>),
    ) -> Self {
        let saved = SavedWindow::from(&*layout.borrow());
        Self {
            settings,
            layout,
            saved,
            finish,
            failures,
        }
    }

    /// Gives the error of the last save, because by then nobody follows `failures`.
    async fn run(mut self) -> Result<(), StoreError> {
        let finish = self.finish.clone();
        loop {
            let changed = finish
                .run_until_cancelled(async {
                    let changed = self.layout.changed().await;
                    sleep(PAUSE).await;
                    changed
                })
                .await;
            let latest = SavedWindow::from(&*self.layout.borrow_and_update());
            let saved = self.save(latest).await;
            if !matches!(changed, Some(Ok(()))) {
                return saved;
            }
            if let Err(error) = saved {
                // One that nobody has seen yet says enough.
                self.failures.try_send(error).unwrap_or(());
            }
        }
    }

    async fn save(&mut self, latest: SavedWindow) -> Result<(), StoreError> {
        if latest != self.saved {
            let value = latest.clone();
            self.settings.save(Setting { key: KEY, value }).await?;
            self.saved = latest;
        }
        Ok(())
    }
}

impl From<&SavedLayout> for SavedWindow {
    fn from(layout: &SavedLayout) -> Self {
        Self {
            frame: layout.window.map(Frame::from),
            display: layout.display.clone(),
            sidebar: layout.sidebar.into(),
            details: layout.details.into(),
            active_tab: layout.active_tab,
            collapsed_folders: layout.collapsed_folders.clone(),
        }
    }
}

impl From<SavedWindow> for SavedLayout {
    fn from(saved: SavedWindow) -> Self {
        Self {
            window: saved.frame.map(WindowBounds::from),
            display: saved.display,
            sidebar: saved.sidebar.into(),
            details: saved.details.into(),
            tabs: Vec::new(),
            active_tab: saved.active_tab,
            collapsed_folders: saved.collapsed_folders,
        }
    }
}

impl From<WindowBounds> for Frame {
    fn from(bounds: WindowBounds) -> Self {
        match bounds {
            WindowBounds::Windowed(bounds) => Self::Windowed(bounds),
            WindowBounds::Maximized(bounds) => Self::Maximized(bounds),
            WindowBounds::Fullscreen(bounds) => Self::Fullscreen(bounds),
        }
    }
}

impl From<Frame> for WindowBounds {
    fn from(frame: Frame) -> Self {
        match frame {
            Frame::Windowed(bounds) => Self::Windowed(bounds),
            Frame::Maximized(bounds) => Self::Maximized(bounds),
            Frame::Fullscreen(bounds) => Self::Fullscreen(bounds),
        }
    }
}

impl From<Panel> for SavedPanel {
    fn from(panel: Panel) -> Self {
        Self {
            width: panel.width,
            is_shown: panel.is_shown(),
        }
    }
}

impl From<SavedPanel> for Panel {
    fn from(saved: SavedPanel) -> Self {
        Self {
            width: saved.width,
            visibility: match saved.is_shown {
                true => Visibility::Shown,
                false => Visibility::Hidden,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use gpui::{point, px, size};
    use tokio::sync::watch;

    use super::*;
    use crate::test_world::World;

    fn layout() -> SavedLayout {
        SavedLayout {
            window: Some(WindowBounds::Maximized(Bounds::new(
                point(px(20.), px(30.)),
                size(px(1000.), px(700.)),
            ))),
            display: Some("a display".to_owned()),
            sidebar: SavedLayout::default().sidebar.resized(px(301.)).toggled(),
            details: SavedLayout::default().details.resized(px(401.)).toggled(),
            tabs: vec![],
            active_tab: 3,
            collapsed_folders: BTreeSet::from([FolderId::generate()]),
        }
    }

    #[test]
    fn a_change_before_the_saver_first_runs_is_saved() {
        let world = World::new(&[]);
        let settings = Settings::new(world.store.clone());
        let (sender, changes) = watch::channel(SavedLayout::default());
        let (failures, _failed) = mpsc::channel(1);
        let finish = CancellationToken::new();
        let saver = WindowSaver::new((settings.clone(), changes), (finish.clone(), failures));
        let changed = layout();
        sender.send_replace(changed.clone());
        finish.cancel();
        world.block_on(async {
            saver.run().await.unwrap();
            assert_eq!(load(&settings).await.unwrap(), changed);
        });
    }

    #[test]
    fn the_last_layout_is_loaded_at_the_next_launch() {
        let world = World::new(&[]);
        let settings = Settings::new(world.store.clone());
        world.block_on(async {
            assert_eq!(load(&settings).await.unwrap(), SavedLayout::default());
            let (sender, layout_changes) = watch::channel(SavedLayout::default());
            let (failures, mut failed) = mpsc::channel(1);
            let finish = CancellationToken::new();
            let saver = WindowSaver::new(
                (settings.clone(), layout_changes),
                (finish.clone(), failures),
            );
            let saving = tokio::spawn(saver.run());
            sender.send_replace(layout());
            // Right after a change, as when somebody quits.
            finish.cancel();
            saving.await.unwrap().unwrap();
            let saved = sender.borrow().clone();
            assert_eq!(load(&settings).await.unwrap(), saved);
            assert!(failed.recv().await.is_none());
        });
    }
}
