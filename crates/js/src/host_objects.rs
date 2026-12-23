use std::{
    collections::HashMap,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use crate::{
    host::{HostClass, HostObject},
    session::Stopped,
};

/// The host objects one script can reach. They are kept here and not in QuickJS, so that a
/// thread stuck in a built-in cannot hold on to a database connection.
pub(crate) struct HostObjects(Mutex<Table>);

enum Table {
    Open {
        next: Key,
        objects: HashMap<Key, Arc<dyn HostObject>>,
    },
    Closed,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Key(u64);

impl HostObjects {
    pub fn new() -> Self {
        Self(Mutex::new(Table::Open {
            next: Key(0),
            objects: HashMap::new(),
        }))
    }

    /// Drops every object, and refuses new ones.
    pub fn close(&self) {
        let open = std::mem::replace(&mut *self.table(), Table::Closed);
        drop(open);
    }

    fn add(&self, object: Arc<dyn HostObject>) -> Result<Key, Stopped> {
        match &mut *self.table() {
            Table::Open { next, objects } => {
                let key = *next;
                *next = Key(key.0 + 1);
                objects.insert(key, object);
                Ok(key)
            }
            Table::Closed => Err(Stopped),
        }
    }

    fn get(&self, key: Key) -> Result<Arc<dyn HostObject>, Stopped> {
        match &*self.table() {
            Table::Open { objects, .. } => objects.get(&key).cloned().ok_or(Stopped),
            Table::Closed => Err(Stopped),
        }
    }

    fn remove(&self, key: Key) -> Option<Arc<dyn HostObject>> {
        match &mut *self.table() {
            Table::Open { objects, .. } => objects.remove(&key),
            Table::Closed => None,
        }
    }

    fn table(&self) -> MutexGuard<'_, Table> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// A place in the table, which is freed when this is dropped.
pub(crate) struct Held {
    class: &'static HostClass,
    key: Key,
    objects: Arc<HostObjects>,
}

impl Held {
    pub fn new(objects: &Arc<HostObjects>, object: Arc<dyn HostObject>) -> Result<Self, Stopped> {
        Ok(Self {
            class: object.class(),
            key: objects.add(object)?,
            objects: Arc::clone(objects),
        })
    }

    pub fn class(&self) -> &'static HostClass {
        self.class
    }

    /// Fails once the script has to end.
    pub fn object(&self) -> Result<Arc<dyn HostObject>, Stopped> {
        self.objects.get(self.key)
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        drop(self.objects.remove(self.key));
    }
}
