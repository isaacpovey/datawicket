use std::time::Duration;

use datawicket_core::connection::TabId;
use datawicket_store::{StoreError, Tab, Tabs, UnreadableTab};
use serde::{Deserialize, Serialize};
use tokio::{
    sync::{mpsc, watch},
    time::sleep,
};
use tokio_util::sync::CancellationToken;

use crate::shell::{SavedLayout, SavedTab, TabKind};

/// Long enough to save a burst of typing once, and short enough to lose next to nothing in a crash.
const PAUSE: Duration = Duration::from_millis(250);

#[derive(Default, Serialize, Deserialize)]
struct NoState {}

pub struct Restored {
    pub tabs: Vec<SavedTab>,
    pub unreadable: Vec<UnreadableTab>,
}

/// Leaves out the kinds of tab this version cannot show. They stay in the store.
pub async fn load(tabs: &Tabs) -> Result<Restored, StoreError> {
    let saved = tabs.load::<NoState>().await?;
    let tabs = saved
        .tabs
        .into_iter()
        .filter_map(|tab| {
            Some(SavedTab {
                id: tab.id,
                kind: TabKind::find(&tab.kind)?,
                connection: tab.connection,
                text: tab.text.as_str().into(),
            })
        })
        .collect();
    Ok(Restored {
        tabs,
        unreadable: saved.unreadable,
    })
}

/// Writes changed tabs one after the other, so that older text never replaces newer text.
pub struct TabSaver {
    pub tabs: Tabs,
    /// What the store holds.
    pub saved: Vec<SavedTab>,
    pub layout: watch::Receiver<SavedLayout>,
    /// Saves what is left and ends.
    pub finish: CancellationToken,
    pub failures: mpsc::Sender<StoreError>,
}

impl TabSaver {
    pub async fn save_changes(mut self) {
        let finish = self.finish.clone();
        loop {
            let changed = finish
                .run_until_cancelled(async {
                    let changed = self.layout.changed().await;
                    sleep(PAUSE).await;
                    changed
                })
                .await;
            let latest = self.layout.borrow_and_update().tabs.clone();
            // After a failure everything is still a change, so the next one saves it too.
            match self.save(&latest).await {
                Ok(()) => self.saved = latest,
                Err(error) => {
                    // Nobody is left to tell once the app is quitting.
                    self.failures.send(error).await.unwrap_or(());
                }
            }
            if !matches!(changed, Some(Ok(()))) {
                return;
            }
        }
    }

    async fn save(&self, latest: &[SavedTab]) -> Result<(), StoreError> {
        for change in changes(&self.saved, latest) {
            match change {
                Change::Save(position, tab) => self.tabs.save(row(position, tab)).await?,
                Change::Delete(id) => match self.tabs.delete(id).await {
                    // Deleted before a later change failed.
                    Err(StoreError::NotFound) => {}
                    deleted => deleted?,
                },
            }
        }
        Ok(())
    }
}

fn row(position: i64, tab: &SavedTab) -> Tab<NoState> {
    Tab {
        id: tab.id,
        position,
        connection: tab.connection,
        kind: tab.kind.id(),
        text: tab.text.to_string(),
        state: NoState {},
    }
}

#[derive(Debug, PartialEq)]
enum Change<'a> {
    Save(i64, &'a SavedTab),
    Delete(TabId),
}

fn changes<'a>(before: &[SavedTab], after: &'a [SavedTab]) -> Vec<Change<'a>> {
    let deleted = before
        .iter()
        .filter(|old| after.iter().all(|new| new.id != old.id))
        .map(|old| Change::Delete(old.id));
    let saved = (0..)
        .zip(after)
        .enumerate()
        .filter(|(index, (_, new))| before.get(*index) != Some(new))
        .map(|(_, (position, new))| Change::Save(position, new));
    deleted.chain(saved).collect()
}

#[cfg(test)]
mod tests {
    use datawicket_secrets::{KeychainSealer, MemorySecrets};
    use datawicket_store::{OpenStore, Store};
    use std::sync::Arc;
    use tempfile::TempDir;
    use tokio::runtime::Runtime;

    use super::*;

    fn tab(text: &str) -> SavedTab {
        SavedTab {
            text: text.into(),
            ..SavedTab::new(TabKind::Console)
        }
    }

    #[test]
    fn only_what_changed_is_written() {
        let [a, b, c] = ["a", "b", "c"].map(tab);
        let mut edited = b.clone();
        edited.text = "b2".into();
        let before = [a.clone(), b.clone()];
        for (after, expected) in [
            (vec![a.clone(), b.clone()], vec![]),
            (
                vec![a.clone(), edited.clone()],
                vec![Change::Save(1, &edited)],
            ),
            (
                vec![a.clone(), b.clone(), c.clone()],
                vec![Change::Save(2, &c)],
            ),
            (
                vec![b.clone()],
                vec![Change::Delete(a.id), Change::Save(0, &b)],
            ),
            (vec![], vec![Change::Delete(a.id), Change::Delete(b.id)]),
        ] {
            assert_eq!(changes(&before, &after), expected);
        }
    }

    #[test]
    fn the_last_keystrokes_before_quitting_are_saved() {
        Runtime::new().unwrap().block_on(async {
            let folder = TempDir::new().unwrap();
            let sealer = KeychainSealer::load(&MemorySecrets::default())
                .await
                .unwrap();
            let store = Store::open(OpenStore {
                path: folder.path().join("datawicket.db"),
                sealer: Arc::new(sealer),
            })
            .await
            .unwrap();
            let tabs = Tabs::new(store);
            let layout = watch::Sender::new(SavedLayout::default());
            let finish = CancellationToken::new();
            let (failures, _) = mpsc::channel(1);
            let saver = tokio::spawn(
                TabSaver {
                    tabs: tabs.clone(),
                    saved: vec![],
                    layout: layout.subscribe(),
                    finish: finish.clone(),
                    failures,
                }
                .save_changes(),
            );
            let show = |tab: &SavedTab| {
                let tabs = vec![tab.clone()];
                layout.send_modify(|layout| layout.tabs = tabs);
            };
            let first = tab("select 1");
            let last = SavedTab {
                text: "select 'é'\n".into(),
                ..first.clone()
            };
            show(&first);
            sleep(PAUSE * 2).await;
            show(&last);
            finish.cancel();
            saver.await.unwrap();
            assert_eq!(load(&tabs).await.unwrap().tabs, [last]);
        });
    }
}
