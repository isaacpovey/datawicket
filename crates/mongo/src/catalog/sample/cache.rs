#[cfg(test)]
mod tests;

use std::{
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use datawicket_core::catalog::{Field, Relation};
use indexmap::IndexMap;
use tokio::{sync::OnceCell, time::Instant};

use crate::catalog::{
    error::CatalogError,
    namespace::{CollectionKind, Namespace},
};

const KEPT_FOR: Duration = Duration::from_secs(10 * 60);
/// Of all collections together, by what each is estimated to take.
const MAX_BYTES: usize = 64 * 1024 * 1024;
/// About what a sample takes besides its fields and relations, with the names it is kept under.
const SAMPLE_BYTES: usize = 1024;

pub(in crate::catalog) struct Sample {
    /// `None` when the collection may not be sampled.
    pub documents: Option<u32>,
    pub fields: Vec<Field>,
    pub relations: Vec<Relation>,
    /// An estimate for the fields and relations.
    pub bytes: usize,
    pub taken_at: Instant,
}

#[derive(Clone, Copy)]
pub(in crate::catalog) enum Age {
    New,
    Recent,
}

pub(in crate::catalog) struct Wanted<'a> {
    pub namespace: &'a Namespace,
    /// `None` when the server has not said it yet.
    pub kind: Option<CollectionKind>,
    pub age: Age,
}

/// Empty while a sample is being taken. Whoever else wants it waits, and takes it over if the
/// first one gives up.
type Slot = Arc<OnceCell<Arc<Sample>>>;

/// Oldest first.
#[derive(Default)]
pub(in crate::catalog) struct Samples(Mutex<IndexMap<Namespace, Slot>>);

impl Samples {
    pub(in crate::catalog) async fn get(
        &self,
        wanted: Wanted<'_>,
        take: impl Future<Output = Result<Sample, CatalogError>>,
    ) -> Result<Arc<Sample>, CatalogError> {
        let slot = self.slot(&wanted);
        if let Some(known) = slot.get() {
            return Ok(Arc::clone(known));
        }
        let taken = slot
            .get_or_try_init(|| async { take.await.map(Arc::new) })
            .await;
        let sample = taken.cloned();
        self.forget_oldest();
        sample
    }

    fn slot(&self, wanted: &Wanted<'_>) -> Slot {
        let mut slots = self.slots();
        let known = slots
            .get(wanted.namespace)
            .filter(|slot| match (slot.get(), wanted.age) {
                (None, _) => true,
                (Some(_), Age::New) => false,
                (Some(sample), Age::Recent) => sample.is_recent(),
            });
        match known {
            Some(slot) => Arc::clone(slot),
            None => {
                let slot = Slot::default();
                // Without this, the new one would take the place of the old one
                slots.shift_remove(wanted.namespace);
                slots.insert(wanted.namespace.clone(), Arc::clone(&slot));
                slot
            }
        }
    }

    fn forget_oldest(&self) {
        let mut slots = self.slots();
        slots.retain(|_, slot| match slot.get() {
            Some(sample) => sample.is_recent(),
            // Somebody is still waiting for it
            None => Arc::strong_count(slot) > 1,
        });
        let bytes = |slot: &Slot| slot.get().map_or(0, |sample| SAMPLE_BYTES + sample.bytes);
        let mut all: usize = slots.values().map(bytes).sum();
        slots.retain(|_, slot| {
            let fits = all <= MAX_BYTES || slot.get().is_none();
            if !fits {
                all -= bytes(slot);
            }
            fits
        });
    }

    pub(in crate::catalog) fn clear(&self) {
        self.slots().clear();
    }

    /// Nothing in here can be left half changed by a panic.
    fn slots(&self) -> MutexGuard<'_, IndexMap<Namespace, Slot>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Sample {
    /// Of something that may not be sampled.
    pub(super) fn withheld() -> Self {
        Self {
            documents: None,
            fields: vec![],
            relations: vec![],
            bytes: 0,
            taken_at: Instant::now(),
        }
    }

    fn is_recent(&self) -> bool {
        self.taken_at.elapsed() < KEPT_FOR
    }
}
