use datawicket_core::connection::{ConnectionId, Environment, TabId};
use datawicket_store::SavedQueryId;
use datawicket_ui::Icon;
use gpui::{AnyElement, App, AppContext, Context, Entity, SharedString, Subscription, Window};
use gpui_component::input::Rope;

use super::{
    Shell,
    layout::{SavedTab, TabKind},
};
use crate::{
    connection_form::{ConnectionForm, Saved, Subject, first_draft},
    console::Console,
    palette::OpenFound,
    services::Services,
};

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

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Content {
    pub connection: Option<ConnectionId>,
    /// Where the text runs, when the connection reaches more than one.
    pub database: Option<String>,
    /// Where it looks for names, when somebody chose that.
    pub schema: Option<String>,
    pub text: Rope,
    pub saved_query: Option<SavedQueryId>,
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
                    cx.subscribe_in(
                        &console,
                        window,
                        |shell, _, found: &OpenFound, window, cx| {
                            shell.open_found(found, (window, cx));
                        },
                    ),
                ],
                view: Box::new(console),
            }
        }
    }
}

/// `tab` is the one the form will be in. `None` when the connection is gone.
pub fn open_form(
    (subject, tab): (Subject, TabId),
    services: &Services,
    (window, cx): (&mut Window, &mut Context<Shell>),
) -> Option<(Entity<ConnectionForm>, OpenView)> {
    let draft = first_draft(subject, services, cx)?;
    let form = cx.new(|cx| ConnectionForm::new((subject, draft, services.clone()), window, cx));
    let view = OpenView {
        changes: vec![
            cx.observe(&form, |_, _, cx| cx.notify()),
            cx.subscribe_in(&form, window, move |shell, _, saved: &Saved, window, cx| {
                shell.finish_form((tab, saved.0), (window, cx));
            }),
        ],
        view: Box::new(form.clone()),
    };
    Some((form, view))
}
