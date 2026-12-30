use datawicket_core::connection::ConnectionId;
use datawicket_store::Item;
use datawicket_ui::{
    ActiveTokens, Button, CONTROL_HEIGHT, CONTROL_RADIUS, ConnectionLabel, Icon, IconName, Tokens,
};
use gpui::{
    ClickEvent, Context, Div, ElementId, InteractiveElement, MouseButton, MouseDownEvent,
    ParentElement, Pixels, SharedString, Stateful, StatefulInteractiveElement, Styled, Window,
    accesskit::Role, div, prelude::FluentBuilder, px, transparent_black,
};
use gpui_component::{input::Input, tooltip::Tooltip};

use super::{
    Sidebar, SidebarEvent,
    drag::{Dragged, draggable},
    link::Status,
    objects::Object,
    rows::{CHANGED_OUTSIDE, Fold, FolderRow, Note, Row, RowKey},
};

/// The gap below a row is part of it, because every row in a virtual list is as high.
pub const ROW_HEIGHT: Pixels = px(29.);
const INDENT: f32 = 16.;
/// Deeper rows look like this one, or no room would be left for the names.
const DEEPEST_INDENT: u16 = 6;
const FINISH_IN_BROWSER: &str = "Finish signing in to AWS in your browser. ⌘. cancels.";

fn indent(depth: usize) -> Pixels {
    let steps = u16::try_from(depth).map_or(DEEPEST_INDENT, |depth| depth.min(DEEPEST_INDENT));
    px(INDENT * f32::from(steps))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Look {
    Plain,
    Selected,
    SelectedWithKeyboard,
}

impl Sidebar {
    pub(super) fn render_row(
        &self,
        row: &Row,
        (window, cx): (&mut Window, &mut Context<Self>),
    ) -> Stateful<Div> {
        let key = row.key();
        let look = match self.selected.as_ref() == Some(&key) {
            true if window.last_input_was_keyboard() && self.list.is_focused(window) => {
                Look::SelectedWithKeyboard
            }
            true if !self.is_left((window, cx)) => Look::Selected,
            _ if self.is_in_front(&key) => Look::Selected,
            _ => Look::Plain,
        };
        let line = match row {
            Row::Folder(folder) => self.folder_line((line(look, cx.tokens()), folder), cx),
            Row::Connection { id, depth } => {
                self.connection_line((line(look, cx.tokens()), *id, *depth), cx)
            }
            Row::Object { object, depth, .. } => object_line(look, (*depth, object), cx.tokens()),
            Row::Note { depth, note, .. } => {
                note_line(line(look, cx.tokens()), (*depth, note), cx.tokens())
            }
            Row::ChangedOutside(_) => changed_outside_line(line(look, cx.tokens()), cx.tokens()),
        };
        let element = div().id(row_id(&key)).h(ROW_HEIGHT).child(line);
        let element = self.handle_clicks((element, key), cx);
        self.handle_drops((element, row), cx)
            .role(Role::TreeItem)
            .when_some(row.name(self.saved(cx)), Stateful::aria_label)
            .aria_selected(look != Look::Plain)
    }

    fn handle_clicks(
        &self,
        (row, key): (Stateful<Div>, RowKey),
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let on_press = key.clone();
        row
            // Before the menu for the selected row opens.
            .capture_any_mouse_down(cx.listener(
                move |sidebar, event: &MouseDownEvent, window, cx| {
                    if event.button == MouseButton::Right {
                        sidebar.menus += 1;
                        sidebar.list.focus(window, cx);
                        sidebar.select(on_press.clone(), cx);
                    }
                },
            ))
            .on_click(cx.listener(move |sidebar, event: &ClickEvent, window, cx| {
                // A click replaces the line below a connection. The second half of a double click
                // would undo what the first one did.
                if matches!(key, RowKey::Note(_)) && event.click_count() > 1 {
                    return;
                }
                let is_renaming = sidebar
                    .renaming
                    .as_ref()
                    .is_some_and(|it| RowKey::Item(it.item) == key);
                if !is_renaming {
                    sidebar.list.focus(window, cx);
                    sidebar.select(key.clone(), cx);
                    sidebar.activate(cx);
                }
            }))
    }

    fn folder_line(&self, (line, folder): (Div, &FolderRow), cx: &mut Context<Self>) -> Div {
        let FolderRow {
            id,
            depth,
            name,
            connections,
            fold,
        } = folder;
        let tokens = cx.tokens();
        let count =
            (*fold == Fold::Collapsed).then(|| faint(connections.to_string().into(), tokens));
        let line = line
            .pl(indent(*depth) + px(5.))
            .text_color(tokens.muted)
            .child(chevron(*fold, tokens));
        let item = Item::Folder(*id);
        match self.rename_box(item) {
            Some(input) => line.child(input),
            None => {
                let label = with_hint(name.clone(), name.clone())
                    .flex_1()
                    .min_w_0()
                    .truncate();
                let label = draggable(
                    label,
                    Dragged {
                        item,
                        name: name.clone(),
                    },
                );
                line.child(label).children(count)
            }
        }
    }

    fn connection_line(
        &self,
        (line, id, depth): (Div, ConnectionId, usize),
        cx: &mut Context<Self>,
    ) -> Div {
        let tokens = cx.tokens();
        let line = line.pl(indent(depth) + px(5.));
        let (Some(connection), Some(link)) = (self.saved(cx).connection(id), self.links.get(&id))
        else {
            return line;
        };
        let fold = if link.contents.is_some() {
            Fold::Open
        } else {
            Fold::Collapsed
        };
        let line = line.child(chevron(fold, tokens));
        let face = connection.face.clone();
        let item = Item::Connection(id);
        if let Some(input) = self.rename_box(item) {
            return line.gap(px(8.)).child(Icon::from(face.logo)).child(input);
        }
        let status = link.status();
        let color = match (&status, &link.contents) {
            (Status::Open, Some(_)) => tokens.text,
            (Status::Open, None)
            | (
                Status::Closed
                | Status::Opening(_)
                | Status::NeedsAwsSignIn { .. }
                | Status::WaitingForBrowser
                | Status::NeedsPassword(_)
                | Status::Failed(_),
                _,
            ) => tokens.muted,
        };
        let dragged = Dragged {
            item,
            name: face.name.clone(),
        };
        let label = ConnectionLabel::new(SharedString::from(id.0.to_string()), face);
        let label = match &status {
            Status::Failed(reason) => label.trouble(reason.clone()),
            Status::Closed
            | Status::Open
            | Status::Opening(_)
            | Status::NeedsAwsSignIn { .. }
            | Status::WaitingForBrowser
            | Status::NeedsPassword(_) => label,
        };
        let label = div().id("connection").flex_1().min_w_0().child(label);
        line.text_color(color)
            .child(draggable(label, dragged))
            .children(status_mark(&status, tokens))
            .child(Self::new_query(id, cx))
    }

    fn new_query(id: ConnectionId, cx: &Context<Self>) -> Button {
        Button::icon_only(IconName::Terminal, "New query")
            .in_a_list()
            .scrolls()
            .size(px(22.))
            .on_click(cx.listener(move |_, _, _, cx| {
                cx.stop_propagation();
                cx.emit(SidebarEvent::NewQuery(id));
            }))
    }

    fn rename_box(&self, item: Item) -> Option<Div> {
        let renaming = self.renaming.as_ref().filter(|it| it.item == item)?;
        let input = Input::new(&renaming.input)
            .aria_label("Name")
            .h(px(24.))
            .px(px(5.));
        Some(div().flex_1().min_w_0().ml(px(-6.)).child(input))
    }
}

fn line(look: Look, tokens: &'static Tokens) -> Div {
    let line = div()
        .h(CONTROL_HEIGHT)
        .pr(px(8.))
        .flex()
        .items_center()
        .gap(px(6.))
        .rounded(CONTROL_RADIUS)
        .border_1()
        .border_color(transparent_black());
    match look {
        Look::Plain => line.hover(|style| style.bg(tokens.hover)),
        Look::Selected => line.bg(tokens.selected),
        Look::SelectedWithKeyboard => line.bg(tokens.selected).border_color(tokens.accent),
    }
}

fn object_line(look: Look, (depth, object): (usize, &Object), tokens: &'static Tokens) -> Div {
    let color = match look {
        Look::Plain => tokens.muted,
        Look::Selected | Look::SelectedWithKeyboard => tokens.text,
    };
    let rows = object.estimated_rows.clone();
    line(look, tokens)
        .pl(indent(depth) + px(32.))
        .text_size(px(12.5))
        .text_color(color)
        .child(
            with_hint(object.name.clone(), object.full_name.clone())
                .flex_1()
                .min_w_0()
                .truncate(),
        )
        .children(rows.map(|rows| faint(rows, tokens)))
}

fn note_line(line: Div, (depth, note): (usize, &Note), tokens: &Tokens) -> Div {
    let line = line
        .pl(indent(depth) + px(32.))
        .text_size(px(12.5))
        .text_color(tokens.dim);
    match note {
        Note::Loading | Note::Empty => line.child(note.text()),
        Note::NeedsAwsSignIn | Note::NeedsPassword => {
            line.text_color(tokens.amber).child(note.text())
        }
        Note::WaitingForBrowser => line
            .child(
                with_hint(note.text().into(), FINISH_IN_BROWSER.into())
                    .flex_1()
                    .min_w_0()
                    .truncate(),
            )
            .child(div().flex_none().text_color(tokens.text).child("Cancel")),
        Note::Failed(reason) => line.text_color(tokens.red).child(
            with_hint(note.text().into(), reason.clone())
                .flex_1()
                .min_w_0()
                .truncate(),
        ),
    }
}

fn changed_outside_line(line: Div, tokens: &Tokens) -> Div {
    const REASON: &str = "Something other than DataWicket changed this connection, so it cannot be \
        opened. Delete it and add it again.";
    line.pl(px(9.))
        .gap(px(8.))
        .text_color(tokens.muted)
        .child(
            div()
                .text_color(tokens.amber)
                .child(Icon::from(IconName::Shield).size(px(15.))),
        )
        .child(
            with_hint(CHANGED_OUTSIDE.into(), REASON.into())
                .flex_1()
                .min_w_0()
                .truncate(),
        )
}

/// What a row adds to the connection's name and environment.
fn status_mark(status: &Status, tokens: &Tokens) -> Option<Stateful<Div>> {
    let (icon, color, hint) = match status {
        Status::Closed | Status::Open => return None,
        Status::Opening(step) => (IconName::Clock, tokens.dim, (*step).into()),
        Status::NeedsAwsSignIn { profile } => (
            IconName::Key,
            tokens.amber,
            format!("AWS session expired for {profile}. Sign in.").into(),
        ),
        Status::WaitingForBrowser => (IconName::Clock, tokens.amber, FINISH_IN_BROWSER.into()),
        Status::NeedsPassword(_) => (
            IconName::Key,
            tokens.amber,
            "No password is saved. Click to enter it.".into(),
        ),
        Status::Failed(reason) => (IconName::Close, tokens.red, reason.clone()),
    };
    let mark = div()
        .id("status")
        .role(Role::Image)
        .aria_label(hint.clone())
        .flex_none()
        .text_color(color)
        .child(Icon::from(icon).size(px(13.)))
        .tooltip(move |window, cx| Tooltip::new(hint.clone()).build(window, cx));
    Some(mark)
}

fn chevron(fold: Fold, tokens: &Tokens) -> Div {
    let icon = match fold {
        Fold::Open => IconName::ChevronDown,
        Fold::Collapsed => IconName::ChevronRight,
    };
    div()
        .flex_none()
        .text_color(tokens.dim)
        .child(Icon::from(icon).size(px(12.)))
}

fn faint(text: SharedString, tokens: &Tokens) -> Div {
    div()
        .flex_none()
        .text_size(px(11.5))
        .text_color(tokens.dim)
        .child(text)
}

fn with_hint(text: SharedString, hint: SharedString) -> Stateful<Div> {
    div()
        .id("name")
        .child(text)
        .tooltip(move |window, cx| Tooltip::new(hint.clone()).build(window, cx))
}

fn row_id(key: &RowKey) -> ElementId {
    let name = match key {
        RowKey::Item(Item::Folder(id)) => format!("folder {}", id.0),
        RowKey::Item(Item::Connection(id)) => format!("connection {}", id.0),
        RowKey::Object(id, path) => format!("object {} {path:?}", id.0),
        RowKey::Note(id) => format!("note {}", id.0),
        RowKey::ChangedOutside(id) => format!("changed outside {}", id.0),
    };
    ElementId::Name(name.into())
}
