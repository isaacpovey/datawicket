//! How many programs may be connected, all together and each.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use datawicket_core::agent::AgentIdentity;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

/// Each connection holds two open files, and macOS gives an app 256 unless it asks for more.
const MOST_CONNECTIONS: usize = 64;
/// One for each session that somebody has open, but not so many that one program can keep the
/// others out.
const MOST_OF_ONE_AGENT: usize = 16;

#[derive(Debug, Clone)]
pub(crate) struct Places {
    free: Arc<Semaphore>,
    taken: Arc<Mutex<HashMap<AgentIdentity, usize>>>,
}

/// Of a caller that nobody has identified yet.
pub(crate) struct Place {
    places: Places,
    _permit: OwnedSemaphorePermit,
}

/// Free again when dropped.
pub(crate) struct AgentPlace {
    place: Place,
    agent: AgentIdentity,
}

impl Places {
    pub(crate) fn new() -> Self {
        Self {
            free: Arc::new(Semaphore::new(MOST_CONNECTIONS)),
            taken: Arc::default(),
        }
    }

    pub(crate) fn take(&self) -> Option<Place> {
        let permit = Arc::clone(&self.free).try_acquire_owned().ok()?;
        Some(Place {
            places: self.clone(),
            _permit: permit,
        })
    }

    /// Nothing in here can be left half changed by a panic.
    fn taken(&self) -> MutexGuard<'_, HashMap<AgentIdentity, usize>> {
        self.taken.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Place {
    /// `None` when this agent has enough of them.
    pub(crate) fn of(self, agent: &AgentIdentity) -> Option<AgentPlace> {
        let mut taken = self.places.taken();
        let its = taken.entry(agent.clone()).or_default();
        if *its >= MOST_OF_ONE_AGENT {
            return None;
        }
        *its += 1;
        drop(taken);
        Some(AgentPlace {
            place: self,
            agent: agent.clone(),
        })
    }
}

impl Drop for AgentPlace {
    fn drop(&mut self) {
        let mut taken = self.place.places.taken();
        match taken.get_mut(&self.agent) {
            Some(its) if *its > 1 => *its -= 1,
            Some(_) | None => drop(taken.remove(&self.agent)),
        }
    }
}
