use std::{
    cmp::Reverse,
    collections::HashMap,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use datawicket_core::catalog::{Field, ObjectKind, Relation};
use tokio::{sync::OnceCell, time::Instant};

use crate::catalog::{error::CatalogError, namespace::Namespace};

const KEPT_FOR: Duration = Duration::from_secs(10 * 60);
/// Of all collections together.
const MAX_BYTES: usize = 64 * 1024 * 1024;

pub(in crate::catalog) struct Sample {
    pub documents: u32,
    pub fields: Vec<Field>,
    pub relations: Vec<Relation>,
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
    pub kind: ObjectKind,
    pub age: Age,
}

/// Empty while a sample is being taken. Whoever else wants it waits, and takes it over if the
/// first one gives up.
type Slot = Arc<OnceCell<Arc<Sample>>>;

#[derive(Default)]
pub(in crate::catalog) struct Samples(Mutex<HashMap<Namespace, Slot>>);

impl Samples {
    pub(super) async fn get(
        &self,
        wanted: Wanted<'_>,
        take: impl Future<Output = Result<Sample, CatalogError>>,
    ) -> Result<Arc<Sample>, CatalogError> {
        let slot = self.slot(&wanted);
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
        let mut taken: Vec<_> = slots
            .iter()
            .filter_map(|(namespace, slot)| Some((namespace.clone(), Arc::clone(slot.get()?))))
            .collect();
        taken.sort_by_key(|(_, sample)| Reverse(sample.taken_at));
        let mut bytes = 0;
        for (namespace, sample) in taken {
            bytes += sample.bytes;
            if bytes > MAX_BYTES {
                slots.remove(&namespace);
            }
        }
    }

    pub(in crate::catalog) fn clear(&self) {
        self.slots().clear();
    }

    /// Nothing in here can be left half changed by a panic.
    fn slots(&self) -> MutexGuard<'_, HashMap<Namespace, Slot>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Sample {
    fn is_recent(&self) -> bool {
        self.taken_at.elapsed() < KEPT_FOR
    }
}
