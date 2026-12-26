use std::time::Duration;

use datawicket_store::{SavedQueryId, StoreError, Tab, TabChange, Tabs, UnreadableTab};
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
struct State {
    /// Missing in tabs from before queries could be saved.
    #[serde(default)]
    saved_query: Option<SavedQueryId>,
    /// Missing in tabs from before a run could choose one.
    #[serde(default)]
    database: Option<String>,
    /// Likewise.
    #[serde(default)]
    schema: Option<String>,
}

pub struct Restored {
    pub tabs: Vec<SavedTab>,
    pub unreadable: Vec<UnreadableTab>,
}

/// Leaves out the kinds of tab this version cannot show. They stay in the store.
pub async fn load(tabs: &Tabs) -> Result<Restored, StoreError> {
    let saved = tabs.load::<State>().await?;
    let tabs = saved
        .tabs
        .into_iter()
        .filter_map(|tab| {
            Some(SavedTab {
                id: tab.id,
                kind: TabKind::find(&tab.kind)?,
                connection: tab.connection,
                database: tab.state.database,
                schema: tab.state.schema,
                text: tab.text.as_str().into(),
                saved_query: tab.state.saved_query,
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
    /// Gives the error of the last save, because by then nobody follows `failures`.
    pub async fn save_changes(mut self) -> Result<(), StoreError> {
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
            let saved = self.save(&latest).await;
            // After a failure everything is still a change, so the next one saves it too.
            if saved.is_ok() {
                self.saved = latest;
            }
            if !matches!(changed, Some(Ok(()))) {
                return saved;
            }
            if let Err(error) = saved {
                // One that nobody has seen yet says enough.
                self.failures.try_send(error).unwrap_or(());
            }
        }
    }

    async fn save(&self, latest: &[SavedTab]) -> Result<(), StoreError> {
        self.tabs.apply(changes(&self.saved, latest)).await
    }
}

fn row(position: i64, tab: &SavedTab) -> Tab<State> {
    Tab {
        id: tab.id,
        position,
        connection: tab.connection,
        kind: tab.kind.id(),
        text: tab.text.to_string(),
        state: State {
            saved_query: tab.saved_query,
            database: tab.database.clone(),
            schema: tab.schema.clone(),
        },
    }
}

fn changes(before: &[SavedTab], after: &[SavedTab]) -> Vec<TabChange<State>> {
    let deleted = before
        .iter()
        .filter(|old| after.iter().all(|new| new.id != old.id))
        .map(|old| TabChange::Delete(old.id));
    let saved = (0..)
        .zip(after)
        .enumerate()
        .filter(|(index, (_, new))| before.get(*index) != Some(new))
        .map(|(_, (position, new))| TabChange::Save(row(position, new)));
    deleted.chain(saved).collect()
}

#[cfg(test)]
mod tests {
    use datawicket_core::connection::TabId;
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

    async fn store() -> (TempDir, Tabs) {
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
        (folder, Tabs::new(store))
    }

    /// The tab, and its new place and text unless it was deleted.
    fn written(change: TabChange<State>) -> (TabId, Option<(i64, String)>) {
        match change {
            TabChange::Save(tab) => (tab.id, Some((tab.position, tab.text))),
            TabChange::Delete(id) => (id, None),
        }
    }

    #[test]
    fn only_what_changed_is_written() {
        let [a, b, c] = ["a", "b", "c"].map(tab);
        let mut edited = b.clone();
        edited.text = "b2".into();
        let saved = |tab: &SavedTab, position| (tab.id, Some((position, tab.text.to_string())));
        let before = [a.clone(), b.clone()];
        for (after, expected) in [
            (vec![a.clone(), b.clone()], vec![]),
            (vec![a.clone(), edited.clone()], vec![saved(&edited, 1)]),
            (vec![a.clone(), b.clone(), c.clone()], vec![saved(&c, 2)]),
            (vec![b.clone()], vec![(a.id, None), saved(&b, 0)]),
            (vec![], vec![(a.id, None), (b.id, None)]),
        ] {
            let changes: Vec<_> = changes(&before, &after).into_iter().map(written).collect();
            assert_eq!(changes, expected);
        }
    }

    #[test]
    fn the_last_keystrokes_before_quitting_are_saved() {
        Runtime::new().unwrap().block_on(async {
            let (_folder, tabs) = store().await;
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
                database: Some("activity".to_owned()),
                schema: Some("sales".to_owned()),
                ..first.clone()
            };
            show(&first);
            sleep(PAUSE * 2).await;
            show(&last);
            finish.cancel();
            saver.await.unwrap().unwrap();
            assert_eq!(load(&tabs).await.unwrap().tabs, [last]);
        });
    }
}
