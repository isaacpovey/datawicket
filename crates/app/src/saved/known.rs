use datawicket_store::{Area, SavedQueries, SavedQuery, SavedQueryId, Store};
use gpui::{Context, Task};

use crate::{
    bridge::Bridge,
    error::AppError,
    store_changes::{SavedPart, follow},
};

/// The saved queries, sorted by name. Follows every change to them.
pub struct KnownQueries {
    pub all: Vec<SavedQuery>,
    _changes: Task<()>,
}

impl KnownQueries {
    pub fn new(
        loaded: Vec<SavedQuery>,
        (store, bridge): (&Store, &Bridge),
        cx: &Context<Self>,
    ) -> Self {
        let queries = SavedQueries::new(store.clone());
        let saved = SavedPart {
            area: Area::SavedQueries,
            load: move || {
                let queries = queries.clone();
                async move { queries.load().await }
            },
            failed: AppError::QueriesNotRead,
        };
        Self {
            all: loaded,
            _changes: follow(saved, Self::replace, (store, bridge, cx)),
        }
    }

    fn replace(&mut self, loaded: Vec<SavedQuery>, cx: &mut Context<Self>) {
        self.all = loaded;
        cx.notify();
    }

    pub fn find(&self, id: SavedQueryId) -> Option<&SavedQuery> {
        self.all.iter().find(|query| query.id == id)
    }
}
