//! A tab about one table or collection. Its rows and its structure are views of their own, each
//! made when it is first looked at.

use datawicket_core::{
    browse::Condition,
    catalog::ObjectRef,
    connection::{ConnectionId, Environment},
};
use datawicket_ui::{Icon, IconName};
use gpui::{
    AnyElement, App, AppContext, Context, Entity, EventEmitter, Focusable, IntoElement, Render,
    SharedString, Subscription, Window,
};

use super::{DataEvent, DataView};
use crate::{
    grid::one_line,
    palette::OpenFound,
    services::{KnownConnection, Services},
    shell::{Content, View},
    sidebar::holds_rows,
    structure::{Page, ShowRows, Structure},
};

pub struct ObjectTab {
    services: Services,
    /// As it was when the tab was opened.
    known: KnownConnection,
    object: ObjectRef,
    front: Front,
    rows: Option<Entity<DataView>>,
    structure: Option<Entity<Structure>>,
    changes: Vec<Subscription>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Front {
    Rows,
    Structure,
}

/// What the tab asks the window to do.
#[derive(Debug, Clone, PartialEq)]
pub enum TabEvent {
    Open(OpenFound),
    OpenRows(ConnectionId, ObjectRef, Vec<Condition>),
    OpenQuery(ConnectionId, String),
}

impl EventEmitter<TabEvent> for ObjectTab {}

type InWindow<'a, 'b> = (&'a mut Window, &'a mut Context<'b, ObjectTab>);

impl ObjectTab {
    pub fn new((known, object): (&KnownConnection, ObjectRef), services: Services) -> Self {
        Self {
            services,
            known: known.clone(),
            front: match holds_rows(object.kind) {
                true => Front::Rows,
                false => Front::Structure,
            },
            object,
            rows: None,
            structure: None,
            changes: Vec::new(),
        }
    }

    pub fn subject(&self) -> (ConnectionId, &ObjectRef) {
        (self.known.id, &self.object)
    }

    pub fn is_about(&self, subject: (ConnectionId, &ObjectRef)) -> bool {
        self.subject() == subject
    }

    fn connection<'a>(&'a self, cx: &'a App) -> &'a KnownConnection {
        let now = self.services.known.read(cx).find(self.known.id);
        now.unwrap_or(&self.known)
    }

    /// Those that meet all of these, or whichever there are already.
    pub fn show_rows(&mut self, conditions: Vec<Condition>, (window, cx): InWindow<'_, '_>) {
        self.front = Front::Rows;
        cx.notify();
        if let Some(rows) = &self.rows {
            if !conditions.is_empty() {
                rows.update(cx, |rows, cx| rows.look_for(conditions, (window, cx)));
            }
            return self.focus_front(window, cx);
        }
        let asked = (self.connection(cx).clone(), self.object.clone(), conditions);
        let services = self.services.clone();
        let rows = cx.new(|cx| {
            let (known, object, conditions) = asked;
            DataView::new((&known, object, conditions), services, (window, cx))
        });
        self.changes.extend([
            // The panel beside it and the strip below it are drawn by the window.
            cx.observe(&rows, |_, _, cx| cx.notify()),
            cx.subscribe_in(&rows, window, |tab, _, event, window, cx| {
                tab.follow_rows(event, (window, cx));
            }),
        ]);
        self.rows = Some(rows);
        self.focus_front(window, cx);
    }

    /// Its first page, or the one there was before, when none is named.
    pub fn show_structure(&mut self, page: Option<Page>, (window, cx): InWindow<'_, '_>) {
        self.front = Front::Structure;
        cx.notify();
        if self.structure.is_none() {
            let asked = (self.connection(cx).clone(), self.object.clone());
            let services = self.services.clone();
            let structure = cx.new(|cx| {
                let (known, object) = asked;
                Structure::new((&known, object), services, (window, cx))
            });
            self.changes.extend([
                cx.observe(&structure, |_, _, cx| cx.notify()),
                cx.subscribe(&structure, |_, _, found: &OpenFound, cx| {
                    cx.emit(TabEvent::Open(found.clone()));
                }),
                cx.subscribe_in(
                    &structure,
                    window,
                    |tab, _, asked: &ShowRows, window, cx| {
                        tab.show_rows(asked.0.clone(), (window, cx));
                    },
                ),
            ]);
            self.structure = Some(structure);
        }
        if let (Some(structure), Some(page)) = (&self.structure, page) {
            structure.update(cx, |it, cx| it.turn_to(page, (window, cx)));
        }
        self.focus_front(window, cx);
    }

    fn follow_rows(&mut self, event: &DataEvent, (window, cx): InWindow<'_, '_>) {
        let connection = self.known.id;
        match event {
            DataEvent::TurnTo(page) => self.show_structure(Some(*page), (window, cx)),
            DataEvent::OpenQuery(text) => {
                cx.emit(TabEvent::OpenQuery(connection, text.clone()));
            }
            // A table can point to itself.
            DataEvent::OpenRows(object, conditions) if *object == self.object => {
                self.show_rows(conditions.clone(), (window, cx));
            }
            DataEvent::OpenRows(object, conditions) => cx.emit(TabEvent::OpenRows(
                connection,
                object.clone(),
                conditions.clone(),
            )),
        }
    }

    fn focus_front(&self, window: &mut Window, cx: &mut Context<Self>) {
        match (self.front, &self.rows, &self.structure) {
            (Front::Rows, Some(rows), _) => rows.focus_handle(cx).focus(window, cx),
            (Front::Structure, _, Some(structure)) => {
                structure.update(cx, |it, cx| it.take_keyboard(window, cx));
            }
            (Front::Rows, None, _) | (Front::Structure, _, None) => {}
        }
    }

    fn rows_in_front(&self) -> Option<&Entity<DataView>> {
        match self.front {
            Front::Rows => self.rows.as_ref(),
            Front::Structure => None,
        }
    }
}

impl View for Entity<ObjectTab> {
    fn title(&self, cx: &App) -> SharedString {
        let name = self.read(cx).object.path.last();
        name.map(|name| one_line(name)).unwrap_or_default()
    }

    fn logo(&self, cx: &App) -> Icon {
        let tab = self.read(cx);
        match tab.services.known.read(cx).find(tab.known.id) {
            Some(known) => known.face.logo.into(),
            None => IconName::Table.into(),
        }
    }

    fn environment(&self, cx: &App) -> Option<Environment> {
        let tab = self.read(cx);
        let known = tab.services.known.read(cx).find(tab.known.id)?;
        Some(known.environment)
    }

    fn content(&self, cx: &App) -> Content {
        let tab = self.read(cx);
        let known = tab.services.known.read(cx).find(tab.known.id);
        Content {
            connection: known.map(|it| it.id),
            ..Content::default()
        }
    }

    fn focus(&self, window: &mut Window, cx: &mut App) {
        self.update(cx, |tab, cx| tab.focus_front(window, cx));
    }

    /// Also while the structure is in front.
    fn lost_on_close(&self, cx: &App) -> Option<SharedString> {
        let rows = self.read(cx).rows.as_ref()?.read(cx);
        rows.has_unsaved().then(|| rows.what_is_unsaved())
    }

    fn render(&self, _: &mut Window, _: &mut App) -> AnyElement {
        self.clone().into_any_element()
    }

    fn footer(&self, _: &mut Window, cx: &mut App) -> Option<AnyElement> {
        let rows = self.read(cx).rows_in_front()?.clone();
        rows.update(cx, |rows, cx| rows.footer(cx))
    }

    fn details(&self, window: &mut Window, cx: &mut App) -> Option<AnyElement> {
        let tab = self.read(cx);
        let (rows, structure) = (tab.rows.clone(), tab.structure.clone());
        match tab.front {
            Front::Rows => rows?.update(cx, |rows, cx| rows.details((window, cx))),
            Front::Structure => structure?.update(cx, |structure, cx| structure.details(cx)),
        }
    }
}

impl Render for ObjectTab {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        match (self.front, &self.rows, &self.structure) {
            (Front::Rows, Some(rows), _) => rows.clone().into_any_element(),
            (Front::Structure, _, Some(structure)) => structure.clone().into_any_element(),
            (Front::Rows, None, _) | (Front::Structure, _, None) => gpui::Empty.into_any_element(),
        }
    }
}
