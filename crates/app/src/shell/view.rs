use datawicket_core::connection::{ConnectionId, Environment};
use datawicket_ui::Icon;
use gpui::{AnyElement, App, AppContext, Context, SharedString, Subscription, Window};
use gpui_component::input::Rope;

use super::{
    Shell,
    layout::{SavedTab, TabKind},
};
use crate::{console::Console, services::Services};

/// What fills a tab. The shell draws the frame around it.
pub trait View {
    fn title(&self, cx: &App) -> SharedString;
    fn logo(&self, cx: &App) -> Icon;
    fn environment(&self, cx: &App) -> Option<Environment>;
    /// What is saved, and comes back when the tab is opened again.
    fn content(&self, cx: &App) -> Content;
    /// Gives the keyboard to the part people type in.
    fn focus(&self, window: &mut Window, cx: &mut App);
    /// Said in the question before closing, when closing would lose something.
    fn lost_on_close(&self, cx: &App) -> Option<SharedString>;
    fn render(&self, window: &mut Window, cx: &mut App) -> AnyElement;
    /// Goes in the strip under the content. No strip when there is nothing to say.
    fn footer(&self, window: &mut Window, cx: &mut App) -> Option<AnyElement>;
    /// Goes in the details panel, when something is selected.
    fn details(&self, window: &mut Window, cx: &mut App) -> Option<AnyElement>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Content {
    pub connection: Option<ConnectionId>,
    pub text: Rope,
}

pub struct OpenView {
    pub view: Box<dyn View>,
    pub changes: Vec<Subscription>,
}

pub fn open_view(
    saved: &SavedTab,
    services: &Services,
    (window, cx): (&mut Window, &mut Context<Shell>),
) -> OpenView {
    match saved.kind {
        TabKind::Console => {
            let services = services.clone();
            let console = cx.new(|cx| Console::new(saved, services, (window, cx)));
            OpenView {
                changes: vec![
                    cx.observe(&console, |_, _, cx| cx.notify()),
                    cx.subscribe_in(
                        &console,
                        window,
                        |shell, _, _: &crate::console::ContentChanged, window, cx| {
                            shell.save(window, cx);
                        },
                    ),
                ],
                view: Box::new(console),
            }
        }
    }
}
