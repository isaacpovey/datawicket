//! What agents want to do and only the person can allow.

mod answers_view;
mod colors;
mod earlier;
mod ending;
mod out_of_view;
mod outside;
mod page;
mod page_view;
mod parts;
mod preview_table;
mod request;
mod request_view;
mod source;
mod source_view;
#[cfg(test)]
mod tests;
mod titles;
mod waiting;
mod words;

use std::time::Duration;

use datawicket_core::engine::Returns;
use datawicket_runtime::{PendingApproval, QuestionId};
use gpui::{App, Context, KeyBinding, SharedString, Task, actions};

use self::{outside::Outside, titles::Listing};
pub use self::{outside::follow_without_main_window, page::ApprovalsPage, waiting::Waiting};
use crate::{
    agents::{name_of, visible},
    main_window,
    services::Services,
    shell::Page,
};

actions!(
    approvals,
    [
        RunOnce,
        Reject,
        SelectPrevious,
        SelectNext,
        ScrollBack,
        ScrollOn,
    ]
);

const CONTEXT: &str = "Approvals";
const TAG: &str = "approval-";

pub fn shortcuts() -> Vec<KeyBinding> {
    vec![
        KeyBinding::new("cmd-enter", RunOnce, Some(CONTEXT)),
        KeyBinding::new("cmd-backspace", Reject, Some(CONTEXT)),
        KeyBinding::new("up", SelectPrevious, Some(CONTEXT)),
        KeyBinding::new("down", SelectNext, Some(CONTEXT)),
        KeyBinding::new("pageup", ScrollBack, Some(CONTEXT)),
        KeyBinding::new("pagedown", ScrollOn, Some(CONTEXT)),
    ]
}

/// Paints again every second, because the time that is left is on the screen.
fn count_down<V: 'static>(cx: &Context<V>) -> Task<()> {
    cx.spawn(async move |view, cx| {
        // An error means that the view is gone.
        while view.update(cx, |_, cx| cx.notify()).is_ok() {
            cx.background_executor().timer(Duration::from_secs(1)).await;
        }
    })
}

/// Where the person can answer it: in the main window if that is open, or in a small one. Does
/// nothing when it does not wait any more.
fn open(question: QuestionId, cx: &mut App) {
    match main_window::is_open(cx) {
        true => show_in_main_window(question, cx),
        false => Outside::open(question, cx),
    }
}

/// The question that a notification or an item in the menu bar is about.
pub fn open_tagged(tag: &str, cx: &mut App) {
    let waiting = Outside::services(cx).waiting.read(cx);
    let question = waiting.questions().find(|it| self::tag(it.id) == tag);
    if let Some(id) = question.map(|it| it.id) {
        open(id, cx);
    }
}

/// Everything that waits, with a tag for [`open_tagged`].
pub fn tagged(services: &Services, cx: &App) -> Vec<(String, String)> {
    let waiting = services.waiting.read(cx).questions();
    let tagged = waiting.map(|question| {
        let label = format!("{}: {}", agent_of(question), in_short(question, services));
        (tag(question.id), label)
    });
    tagged.collect()
}

/// Never the same for another question, also after a restart. macOS keeps notifications for longer.
fn tag(question: QuestionId) -> String {
    format!("{TAG}{question}")
}

/// Opens the main window if needed.
fn show_in_main_window(question: QuestionId, cx: &mut App) {
    let waiting = Outside::services(cx).waiting.clone();
    if waiting.read(cx).find(question).is_some() {
        waiting.update(cx, |waiting, cx| waiting.ask_for(question, cx));
        main_window::open_page(Page::Approvals, cx);
    }
}

/// Such as "Update 1,284 rows in orders on shop-prod". Holds no values, and nothing that the
/// agent wrote apart from the names it uses.
fn in_short(question: &PendingApproval, services: &Services) -> String {
    let connection = &question.request.connection;
    let task = task_of(question, services);
    let connection = visible(&connection.name);
    format!("{} on {connection}", titles::capitalised(&task))
}

fn task_of(question: &PendingApproval, services: &Services) -> String {
    let listing = Listing::of(question);
    let returns = returns_of(question, services);
    titles::task((&question.operations, listing), returns)
}

fn returns_of(question: &PendingApproval, services: &Services) -> Returns {
    let engine = services.engines.find(&question.request.connection.engine);
    engine.map_or(Returns::Rows, |engine| engine.descriptor().returns)
}

/// For the sidebar. `None` when no agent waits.
pub fn who_waits(waiting: &Waiting) -> Option<String> {
    let mut names: Vec<_> = waiting.questions().map(|it| agent_of(it)).collect();
    names.sort();
    names.dedup();
    match names.as_slice() {
        [] => None,
        [name] => Some(format!("{name} is waiting for you")),
        names => Some(format!("{} agents are waiting for you", names.len())),
    }
}

fn agent_of(question: &PendingApproval) -> SharedString {
    let caller = &question.request.caller;
    name_of((&caller.identity, &caller.name))
}
