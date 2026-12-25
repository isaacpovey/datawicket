mod outside;
mod page;
mod request;

use std::time::Duration;

use datawicket_core::connection::Environment;
use datawicket_runtime::{OperationPreview, QuestionId};
use gpui::{
    AppContext, Entity, Focusable, TestAppContext, VisualTestContext, Window, point, px, size,
};
use gpui_component::Root;

use super::{
    page::{ApprovalsPage, Shown},
    request::{Request, Stage},
    source_view::End,
};
use crate::{
    actions,
    services::Services,
    test_world::{World, wait_until},
};

/// More than input is ignored for.
const A_WHILE: Duration = Duration::from_millis(600);

fn prepare(cx: &mut TestAppContext) {
    cx.update(|cx| {
        datawicket_ui::init(cx).unwrap();
        actions::init(cx);
    });
}

/// Where agents may read, and have to ask before they change something.
fn staging() -> World {
    World::new(&[Environment::Staging])
}

fn look_at_it(cx: &mut VisualTestContext) {
    cx.run_until_parked();
    cx.executor().advance_clock(A_WHILE);
    cx.run_until_parked();
}

fn is_ended(request: &Entity<Request>, cx: &VisualTestContext) -> bool {
    request.read_with(cx, |request, _| matches!(request.stage, Stage::Ended(_)))
}

fn shown(page: &Entity<ApprovalsPage>, cx: &VisualTestContext) -> Option<Entity<Request>> {
    page.read_with(cx, |page, _| match &page.shown {
        Shown::Request(request) => Some(request.clone()),
        Shown::Nothing | Shown::Earlier(_) => None,
    })
}

fn has_seen_the_end(request: &Entity<Request>, cx: &VisualTestContext) -> bool {
    request.read_with(cx, |request, cx| request.source.read(cx).end() == End::Seen)
}

/// Once nothing about them changes by itself any more, which would start the wait again.
#[track_caller]
fn wait_for_questions(count: usize, (services, cx): (&Services, &mut VisualTestContext)) {
    wait_until(cx, |cx| {
        waiting(services, cx).len() == count && is_everything_counted(services, cx)
    });
}

fn is_everything_counted(services: &Services, cx: &VisualTestContext) -> bool {
    services.waiting.read_with(cx, |waiting, _| {
        let mut operations = waiting.questions().flat_map(|it| &it.operations);
        operations.all(|it| it.preview != OperationPreview::Awaited)
    })
}

fn waiting(services: &Services, cx: &VisualTestContext) -> Vec<QuestionId> {
    services.waiting.read_with(cx, |waiting, _| {
        waiting.questions().map(|it| it.id).collect()
    })
}
