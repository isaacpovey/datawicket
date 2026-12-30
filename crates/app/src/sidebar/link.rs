use std::time::Instant;

use datawicket_core::connection::ConnectionId;
use datawicket_runtime::{
    ConnectionError, ConnectionSettings, ConnectionState, Owner, SessionKey, Step,
};
use gpui::{Context, SharedString, Task};
use tokio::sync::watch;

use super::{Sidebar, objects::Contents};
use crate::console::{SHOWN_AFTER, sentence};

/// What the sidebar follows of one saved connection.
pub struct Link {
    pub connection: ConnectionSettings,
    state: watch::Receiver<ConnectionState>,
    /// `None` while the connection is folded up.
    pub contents: Option<Contents>,
    /// When it last started to open.
    pub asked: Option<Instant>,
    pub sign_in: SignIn,
    pub work: Option<Work>,
    _changes: Task<()>,
}

/// Opening, listing, or signing in to AWS. Dropping it gives up.
pub struct Work {
    /// What is in the connection changed after this began to list it.
    pub is_outdated: bool,
    _steps: Task<()>,
}

impl Work {
    pub fn new(steps: Task<()>) -> Self {
        Self {
            is_outdated: false,
            _steps: steps,
        }
    }
}

/// Signing in to AWS, which happens in the browser.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SignIn {
    NotAsked,
    Waiting,
    Failed(SharedString),
}

/// What a row says about its connection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    Closed,
    Opening(&'static str),
    Open,
    NeedsAwsSignIn {
        profile: String,
    },
    WaitingForBrowser,
    /// Of a pair, this can be the reader.
    NeedsPassword(ConnectionId),
    Failed(SharedString),
}

impl Link {
    pub fn new(
        (connection, state): (ConnectionSettings, watch::Receiver<ConnectionState>),
        cx: &Context<Sidebar>,
    ) -> Self {
        let mut changes = state.clone();
        Self {
            connection,
            state,
            contents: None,
            asked: None,
            sign_in: SignIn::NotAsked,
            work: None,
            _changes: cx.spawn(async move |sidebar, cx| {
                while changes.changed().await.is_ok()
                    && sidebar.update(cx, Sidebar::state_changed).is_ok()
                {}
            }),
        }
    }

    pub fn status(&self) -> Status {
        match &self.sign_in {
            SignIn::Waiting => Status::WaitingForBrowser,
            SignIn::Failed(reason) => Status::Failed(reason.clone()),
            SignIn::NotAsked => match (
                status(&self.state.borrow(), self.progress()),
                &self.contents,
            ) {
                (Status::Open, Some(Contents::Outdated(_, reason))) => {
                    Status::Failed(format!("This list may be out of date. {reason}").into())
                }
                (status, _) => status,
            },
        }
    }

    /// Whether a change in the connection can make this wrong. What it lists once it has opened has
    /// the change already.
    pub fn shows_what_is_there(&self) -> bool {
        self.contents.is_some()
            && self.sign_in != SignIn::Waiting
            && matches!(*self.state.borrow(), ConnectionState::Open)
    }

    /// While the connection is still opening, its own row says so.
    pub fn contents_to_show(&self) -> Option<&Contents> {
        match self.status() {
            Status::NeedsAwsSignIn { .. } => return Some(&Contents::NeedsAwsSignIn),
            Status::WaitingForBrowser => return Some(&Contents::WaitingForBrowser),
            Status::NeedsPassword(_) => return Some(&Contents::NeedsPassword),
            Status::Closed | Status::Opening(_) | Status::Open | Status::Failed(_) => {}
        }
        let contents = self.contents.as_ref()?;
        let is_open = matches!(*self.state.borrow(), ConnectionState::Open);
        let is_worth_showing = *contents != Contents::Loading
            || (is_open && self.progress() == Progress::WorthShowing);
        is_worth_showing.then_some(contents)
    }

    fn progress(&self) -> Progress {
        match self
            .asked
            .is_some_and(|asked| asked.elapsed() < SHOWN_AFTER)
        {
            true => Progress::TooEarly,
            false => Progress::WorthShowing,
        }
    }
}

/// Showing progress for something that ends at once would only flicker.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Progress {
    TooEarly,
    WorthShowing,
}

fn status(state: &ConnectionState, progress: Progress) -> Status {
    match (state, progress) {
        (ConnectionState::Closed, _) | (ConnectionState::Opening(_), Progress::TooEarly) => {
            Status::Closed
        }
        (ConnectionState::Opening(step), Progress::WorthShowing) => Status::Opening(match step {
            Step::AwsSession => "Checking the AWS session",
            Step::Tunnel => "Opening the tunnel",
            Step::Certificate | Step::SignIn => "Signing in",
        }),
        (ConnectionState::Open, _) => Status::Open,
        (ConnectionState::NeedsAwsSignIn { profile }, _) => Status::NeedsAwsSignIn {
            profile: profile.clone(),
        },
        (ConnectionState::Failed(ConnectionError::NoPassword(id)), _) => Status::NeedsPassword(*id),
        (ConnectionState::Failed(error), _) => Status::Failed(sentence(&error.to_string()).into()),
    }
}

pub fn person(connection: ConnectionId) -> SessionKey {
    SessionKey {
        connection,
        owner: Owner::Person,
    }
}
