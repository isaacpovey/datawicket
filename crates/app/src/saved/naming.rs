use std::rc::Rc;

use datawicket_core::connection::ConnectionId;
use datawicket_store::{SavedQueries, SavedQuery, SavedQueryId};
use datawicket_ui::{FIELD_HEIGHT, FIELD_RADIUS, SegmentedControl};
use gpui::{
    App, AppContext, Context, Entity, IntoElement, ParentElement, Render, SharedString, Styled,
    Window, div, px,
};
use gpui_component::{
    WindowExt,
    input::{Input, InputState},
};
use time::OffsetDateTime;

use crate::{error::AppError, services::Services};

/// The name of a query, and whether it is for one connection or for any.
struct Naming {
    query: SavedQuery,
    input: Entity<InputState>,
    /// The connection it can be kept for.
    connection: Option<(ConnectionId, SharedString)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    New,
    Rename,
}

/// Saves the query under the name that is given, and then tells which one it was.
pub fn ask_for_name(
    (query, reason, on_saved): (
        SavedQuery,
        Reason,
        impl Fn(SavedQueryId, &mut App) + 'static,
    ),
    services: &Services,
    (window, cx): (&mut Window, &mut App),
) {
    let naming = cx.new(|cx| Naming::new(query, services, (window, cx)));
    let (services, on_saved) = (services.clone(), Rc::new(on_saved));
    let input = naming.read(cx).input.clone();
    let (title, save) = match reason {
        Reason::New => ("Save this query", "Save"),
        Reason::Rename => ("Rename this query", "Rename"),
    };
    window.open_alert_dialog(cx, move |alert, _, _| {
        let (naming, services) = (naming.clone(), services.clone());
        let on_saved = Rc::clone(&on_saved);
        alert
            .title(title)
            .description(naming.clone())
            .show_cancel(true)
            .ok_text(save)
            .on_ok(move |_, _, cx| match naming.read(cx).named(cx) {
                Some(query) => {
                    let id = query.id;
                    save_query(query, &services, cx);
                    on_saved(id, cx);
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

pub fn save_query(query: SavedQuery, services: &Services, cx: &App) {
    let queries = SavedQueries::new(services.store.clone());
    let query = SavedQuery {
        updated_at: OffsetDateTime::now_utc(),
        ..query
    };
    let work = async move {
        queries
            .save(query)
            .await
            .map_err(AppError::QueriesNotChanged)
    };
    services.change(work, cx);
}

impl Naming {
    fn new(
        query: SavedQuery,
        services: &Services,
        (window, cx): (&mut Window, &mut Context<Self>),
    ) -> Self {
        let known = services.known.read(cx);
        let connection = query.connection.and_then(|id| known.find(id));
        Self {
            connection: connection.map(|it| (it.id, it.face.name.clone())),
            input: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder("Name")
                    .default_value(query.name.clone())
            }),
            query,
        }
    }

    /// `None` while there is no name.
    fn named(&self, cx: &App) -> Option<SavedQuery> {
        let name = self.input.read(cx).value().trim().to_owned();
        (!name.is_empty()).then(|| SavedQuery {
            name,
            ..self.query.clone()
        })
    }

    fn use_on(&mut self, connection: Option<ConnectionId>, cx: &mut Context<Self>) {
        self.query.connection = connection;
        cx.notify();
    }
}

impl Render for Naming {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let choice = self.connection.clone().map(|(id, name)| {
            SegmentedControl::new("use on", self.query.connection)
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
