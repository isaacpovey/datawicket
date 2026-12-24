use std::rc::Rc;

use datawicket_core::connection::ConnectionId;
use datawicket_store::QueryName;
use datawicket_ui::{FIELD_HEIGHT, FIELD_RADIUS, SegmentedControl};
use gpui::{
    App, AppContext, Context, Entity, IntoElement, ParentElement, Render, SharedString, Styled,
    Window, div, px,
};
use gpui_component::{
    WindowExt,
    input::{Input, InputState},
};

use crate::services::Services;

/// The name of a query, and whether it is for one connection or for any.
struct Naming {
    input: Entity<InputState>,
    /// The connection it can be kept for.
    connection: Option<(ConnectionId, SharedString)>,
    chosen: Option<ConnectionId>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    New,
    Rename,
}

pub fn ask_for_name(
    (name, reason, on_named): (QueryName, Reason, impl Fn(QueryName, &mut App) + 'static),
    services: &Services,
    (window, cx): (&mut Window, &mut App),
) {
    let naming = cx.new(|cx| Naming::new(name, services, (window, cx)));
    let on_named = Rc::new(on_named);
    let input = naming.read(cx).input.clone();
    let (title, save) = match reason {
        Reason::New => ("Save this query", "Save"),
        Reason::Rename => ("Rename this query", "Rename"),
    };
    window.open_alert_dialog(cx, move |alert, _, _| {
        let (naming, on_named) = (naming.clone(), Rc::clone(&on_named));
        alert
            .title(title)
            .description(naming.clone())
            .show_cancel(true)
            .ok_text(save)
            .on_ok(move |_, _, cx| match naming.read(cx).named(cx) {
                Some(name) => {
                    on_named(name, cx);
                    true
                }
                None => false,
            })
    });
    input.update(cx, |input, cx| {
        input.focus(window, cx);
        input.select_all(window, cx);
    });
}

impl Naming {
    fn new(
        QueryName { name, connection }: QueryName,
        services: &Services,
        (window, cx): (&mut Window, &mut Context<Self>),
    ) -> Self {
        let known = services.known.read(cx);
        let known = connection.and_then(|id| known.find(id));
        Self {
            connection: known.map(|it| (it.id, it.face.name.clone())),
            input: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder("Name")
                    .default_value(name)
            }),
            chosen: connection,
        }
    }

    /// `None` while there is no name.
    fn named(&self, cx: &App) -> Option<QueryName> {
        let name = self.input.read(cx).value().trim().to_owned();
        (!name.is_empty()).then_some(QueryName {
            name,
            connection: self.chosen,
        })
    }

    fn use_on(&mut self, connection: Option<ConnectionId>, cx: &mut Context<Self>) {
        self.chosen = connection;
        cx.notify();
    }
}

impl Render for Naming {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let choice = self.connection.clone().map(|(id, name)| {
            SegmentedControl::new("use on", self.chosen)
                .segment(Some(id), format!("Only {name}"))
                .segment(None, "Any connection")
                .on_select(cx.listener(|naming, connection, _, cx| {
                    naming.use_on(*connection, cx);
                }))
        });
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .pt(px(4.))
            .child(
                Input::new(&self.input)
                    .aria_label("Name")
                    .h(FIELD_HEIGHT)
                    .rounded(FIELD_RADIUS),
            )
            .children(choice.map(|choice| div().flex().child(choice)))
    }
}
