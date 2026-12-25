//! Which programs may use the databases, and what they may do there.

mod asking;
mod aws_notice;
mod guard;
mod guide;
mod guide_view;
mod identity;
mod installing;
mod known;
mod local_time;
mod main_window_sheet;
mod page;
mod panel;
mod pointer;
mod question;
mod recipes;
mod row_view;
mod rows;
mod serving;
mod sheet;
mod sheet_view;
mod small_window;
#[cfg(test)]
mod tests;
mod ticks;
mod view;
mod visible;
mod words;

use datawicket_runtime::AgentAccess;
use datawicket_store::StoreError;
use gpui::{App, KeyBinding, actions};
use time::OffsetDateTime;

pub use self::{
    asking::Asking,
    guide::{Guide, quit},
    installing::Setup,
    known::{AgentStore, KnownAgents, SavedAccess},
    main_window_sheet::MainWindowSheet,
    page::AgentsPage,
    serving::{Reachable, Serving, serve},
    small_window::show_without_main_window,
};
use crate::{error::AppError, services::Services};

actions!(
    agents,
    [
        SelectPrevious,
        SelectNext,
        GoLeft,
        GoRight,
        Act,
        NotNow,
        CloseGuide
    ]
);

const LIST_CONTEXT: &str = "Agents";
const TICKS_CONTEXT: &str = "AgentConnections";
const SHEET_CONTEXT: &str = "ConnectSheet";
const GUIDE_CONTEXT: &str = "ConnectAnAgent";

pub fn shortcuts() -> Vec<KeyBinding> {
    let lists = [LIST_CONTEXT, TICKS_CONTEXT].into_iter().flat_map(|list| {
        [
            KeyBinding::new("up", SelectPrevious, Some(list)),
            KeyBinding::new("down", SelectNext, Some(list)),
            KeyBinding::new("space", Act, Some(list)),
        ]
    });
    let others = [
        KeyBinding::new("left", GoLeft, Some(LIST_CONTEXT)),
        KeyBinding::new("right", GoRight, Some(LIST_CONTEXT)),
        KeyBinding::new("enter", Act, Some(LIST_CONTEXT)),
        KeyBinding::new("escape", NotNow, Some(SHEET_CONTEXT)),
        KeyBinding::new("escape", CloseGuide, Some(GUIDE_CONTEXT)),
        KeyBinding::new("up", SelectPrevious, Some(GUIDE_CONTEXT)),
        KeyBinding::new("down", SelectNext, Some(GUIDE_CONTEXT)),
    ];
    lists.chain(others).collect()
}

/// Shows an error when it fails. The page follows what is saved, so it never shows more than that.
fn change_access<W>(change: impl FnOnce(AgentStore) -> W, (services, cx): (&Services, &App))
where
    W: Future<Output = Result<(), StoreError>> + Send + 'static,
{
    change_access_or((change, |_| {}), (services, cx));
}

/// Also does something else when it fails.
fn change_access_or<W>(
    (change, when_failed): (
        impl FnOnce(AgentStore) -> W,
        impl FnOnce(&mut App) + 'static,
    ),
    (services, cx): (&Services, &App),
) where
    W: Future<Output = Result<(), StoreError>> + Send + 'static,
{
    let changed = change(services.agents.read(cx).store.clone());
    let work = async move { changed.await.map_err(AppError::AgentsNotChanged) };
    services.change_or((work, when_failed), cx);
}

/// For the sidebar.
pub fn in_short(services: &Services, cx: &App) -> String {
    if services.reachable.is_err() {
        return "cannot connect".to_owned();
    }
    if services.asking.read(cx).waiting().is_some() {
        return "1 waiting for you".to_owned();
    }
    match services.agents.read(cx).read() {
        Err(_) => "could not be read".to_owned(),
        Ok(saved) => match (saved.access, saved.connected(OffsetDateTime::now_utc())) {
            (AgentAccess::Paused, _) => "all paused".to_owned(),
            (AgentAccess::On, 0) => "none connected".to_owned(),
            (AgentAccess::On, connected) => format!("{connected} connected"),
        },
    }
}
