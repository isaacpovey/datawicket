//! Tells the person that an agent cannot go on until they sign in to AWS.

use std::{
    collections::HashMap,
    sync::{Mutex, PoisonError},
};

use datawicket_core::agent::AgentIdentity;
use time::{Duration, OffsetDateTime};
use tokio::sync::broadcast;

/// An agent that tries again and again must not bury the person in notifications.
const QUIET_FOR: Duration = Duration::minutes(10);
/// For a listener that is slow to look.
const MOST_UNSEEN: usize = 16;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExpiredSession {
    /// The AWS profile to sign in to.
    pub profile: String,
    /// The agent that needs it.
    pub agent: AgentIdentity,
    /// Its own words, unless the identity says otherwise. For display only.
    pub name: String,
}

pub(super) struct ExpiredSessions {
    announced: broadcast::Sender<ExpiredSession>,
    last: Mutex<HashMap<String, OffsetDateTime>>,
}

impl ExpiredSessions {
    pub(super) fn new() -> Self {
        Self {
            announced: broadcast::Sender::new(MOST_UNSEEN),
            last: Mutex::default(),
        }
    }

    pub(super) fn subscribe(&self) -> broadcast::Receiver<ExpiredSession> {
        self.announced.subscribe()
    }

    pub(super) fn announce(&self, (session, now): (ExpiredSession, OffsetDateTime)) {
        // Nothing in here can be left half changed by a panic.
        let mut last = self.last.lock().unwrap_or_else(PoisonError::into_inner);
        last.retain(|_, at| now - *at < QUIET_FOR);
        if last.contains_key(&session.profile) {
            return;
        }
        last.insert(session.profile.clone(), now);
        // It fails when nobody listens.
        self.announced.send(session).ok();
    }
}
