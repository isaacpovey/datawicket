mod guide;
mod page;
mod serving;
mod sheet;
mod stopping;

use std::{collections::BTreeSet, time::Duration};

use datawicket_core::connection::Environment;
use datawicket_store::Agents;
use gpui::{
    AppContext, Context, Entity, Focusable, IntoElement, ParentElement, Render, Styled,
    TestAppContext, VisualTestContext, Window, div, px,
};
use gpui_component::Root;
use time::OffsetDateTime;

use super::page::AgentsPage;
use crate::{
    actions,
    services::Services,
    test_world::{
        World,
        programs::{signed, soon_enough, unverified},
    },
};

/// More than input is ignored for.
const A_WHILE: Duration = Duration::from_millis(600);

fn prepare(cx: &mut TestAppContext) {
    cx.update(|cx| {
        datawicket_ui::init(cx).unwrap();
        actions::init(cx);
    });
}

fn all_environments() -> World {
    World::new(&[
        Environment::Development,
        Environment::Staging,
        Environment::Production,
    ])
}

/// The page with its panel, as the shell shows them.
struct SideBySide(Entity<AgentsPage>);

impl Render for SideBySide {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let panel = self.0.read(cx).panel();
        div()
            .size_full()
            .flex()
            .child(div().flex_1().min_w_0().child(self.0.clone()))
            .child(div().w(px(320.)).child(panel))
    }
}

fn open_page<'a>(
    world: &World,
    cx: &'a mut TestAppContext,
) -> (Entity<AgentsPage>, Services, &'a mut VisualTestContext) {
    prepare(cx);
    let services = world.services(cx);
    let (page, cx) = show_page(&services, cx);
    (page, services, cx)
}

fn show_page<'a>(
    services: &Services,
    cx: &'a mut TestAppContext,
) -> (Entity<AgentsPage>, &'a mut VisualTestContext) {
    let page = cx.new(|cx| AgentsPage::new(services.clone(), cx));
    let shown = page.clone();
    let (_, cx) = cx.add_window_view(|window, cx| {
        let both = cx.new(|_| SideBySide(shown));
        Root::new(both, window, cx)
    });
    cx.update(|window, cx| {
        window.activate_window();
        page.focus_handle(cx).focus(window, cx);
    });
    cx.run_until_parked();
    (page, cx)
}
