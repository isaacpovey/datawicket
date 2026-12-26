use std::{collections::BTreeSet, ops::Range};

use datawicket_core::connection::{ConnectionId, Environment};
use datawicket_ui::{
    ActiveTokens, ConnectionFace, ConnectionLabel, Icon, IconName, Tokens, on_press,
};
use gpui::{
    App, Context, Div, Entity, EventEmitter, FocusHandle, Focusable, InteractiveElement,
    IntoElement, ParentElement, Pixels, Render, ScrollStrategy, Stateful,
    StatefulInteractiveElement, Styled, Subscription, UniformListScrollHandle, Window,
    accesskit::{Role, Toggled},
    div,
    prelude::FluentBuilder,
    px, transparent_black, uniform_list,
};

use super::{Act, SelectNext, SelectPrevious, TICKS_CONTEXT, known::Sight, pointer::Pointer};
use crate::{saved_tree::SavedTree, search_list::Step, services::KnownConnections};

const ROW_HEIGHT: Pixels = px(38.);
/// Above the list of them.
pub const CONNECTIONS: &str = "Connections it can see";

/// The person ticked this connection, or took its tick away. Whoever has the list knows which, and
/// decides what becomes of it.
#[derive(Debug, Clone, Copy)]
pub struct Tick(pub ConnectionId);

/// The connections with a box to tick for each one that an agent can see.
pub struct Ticks {
    rows: Vec<Tickable>,
    ticked: BTreeSet<ConnectionId>,
    place: Place,
    pointer: Pointer<ConnectionId>,
    focus: FocusHandle,
    scroll: UniformListScrollHandle,
    _known: Subscription,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    /// In the order of the sidebar.
    Panel,
    /// With what is harmless first, and lines in between.
    Question,
}

struct Tickable {
    id: ConnectionId,
    face: ConnectionFace,
}

impl EventEmitter<Tick> for Ticks {}

impl Ticks {
    pub fn new((known, place): (&Entity<KnownConnections>, Place), cx: &mut Context<Self>) -> Self {
        let rows = tickables((&known.read(cx).tree, place));
        Self {
            ticked: BTreeSet::new(),
            place,
            pointer: Pointer::new(rows.iter().map(|row| row.id).collect()),
            rows,
            focus: cx.focus_handle(),
            scroll: UniformListScrollHandle::new(),
            _known: cx.observe(known, |ticks, known, cx| {
                ticks.rows = tickables((&known.read(cx).tree, ticks.place));
                let ids = ticks.rows.iter().map(|row| row.id);
                ticks.pointer.list(ids.collect());
                cx.notify();
            }),
        }
    }

    pub fn show(&mut self, ticked: BTreeSet<ConnectionId>, cx: &mut Context<Self>) {
        self.ticked = ticked;
        cx.notify();
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    /// High enough for all rows, up to so many. Half a row then shows that there are more.
    pub fn height(&self, most: usize) -> Pixels {
        let rows: Pixels = (0..most).zip(&self.rows).map(|_| ROW_HEIGHT).sum();
        match self.rows.len() > most {
            true => rows + ROW_HEIGHT / 2.,
            false => rows,
        }
    }

    fn step(&mut self, step: Step, cx: &mut Context<Self>) {
        self.pointer.step(step);
        self.scroll
            .scroll_to_item(self.pointer.position(), ScrollStrategy::Nearest);
        cx.notify();
    }

    fn tick_selected(&self, cx: &mut Context<Self>) {
        if let Some(connection) = self.pointer.selected() {
            cx.emit(Tick(*connection));
        }
    }

    pub fn len(&self) -> usize {
        self.rows.len()
    }

    pub fn sight_of(&self, connection: ConnectionId) -> Sight {
        match self.ticked.contains(&connection) {
            true => Sight::Shown,
            false => Sight::Hidden,
        }
    }

    fn row(&self, row: &Tickable, (window, cx): (&Window, &Context<Self>)) -> Stateful<Div> {
        let tokens = cx.tokens();
        let id = row.id;
        let sight = self.sight_of(id);
        // GPUI would also point at it while something around the list has the keyboard.
        let is_current = self.focus.is_focused(window) && self.pointer.selected() == Some(&id);
        let is_pointed_at = is_current && window.last_input_was_keyboard();
        let label = ConnectionLabel::new("name", row.face.clone());
        let row = div()
            .id(id.0)
            .role(Role::CheckBox)
            .aria_label(row.face.in_words())
            .aria_toggled(Toggled::from(sight == Sight::Shown))
            .when(is_current, |row| row.aria_active_descendant())
            .size_full()
            .px(px(13.))
            .flex()
            .items_center()
            .gap(px(10.))
            .border_1()
            .border_color(match is_pointed_at {
                true => tokens.accent,
                false => transparent_black(),
            })
            .rounded(px(6.))
            .hover(|style| style.bg(tokens.hover))
            .text_color(match sight {
                Sight::Shown => tokens.text,
                Sight::Hidden => tokens.muted,
            })
            .child(tick_box(sight, tokens))
            .child(div().flex_1().min_w_0().child(label));
        on_press(
            row,
            cx.listener(move |ticks, _: &(), window, cx| {
                ticks.focus.focus(window, cx);
                if ticks.pointer.point_at(&id) {
                    cx.emit(Tick(id));
                }
            }),
        )
    }
}

/// What a screen reader gets above the list of connections, of which only so many are in view.
pub fn list_of((all, most_in_view): (usize, usize)) -> String {
    match all > most_in_view {
        true => format!(
            "{CONNECTIONS}. There are {all}, and only those in view are read. The arrow \
             keys go to the others."
        ),
        false => CONNECTIONS.to_owned(),
    }
}

fn tick_box(sight: Sight, tokens: &Tokens) -> Div {
    let tick_box = div()
        .size(px(16.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(4.))
        .border_1();
    match sight {
        Sight::Shown => tick_box
            .bg(tokens.accent)
            .border_color(tokens.accent)
            .text_color(tokens.background)
            .child(Icon::from(IconName::Check).size(px(12.))),
        Sight::Hidden => tick_box.border_color(tokens.dim),
    }
}

fn tickables((tree, place): (&SavedTree, Place)) -> Vec<Tickable> {
    let mut connections = tree.in_order();
    match place {
        Place::Panel => {}
        Place::Question => connections.sort_by_key(|it| match it.environment {
            Environment::Development => 0,
            Environment::Staging => 1,
            Environment::Production => 2,
        }),
    }
    let folders = tree.folder_paths();
    let has_namesake = |name: &str| {
        let same = connections.iter().filter(|it| it.saved.name == name);
        same.count() > 1
    };
    let rows = connections.iter().map(|it| {
        let folder = folders
            .iter()
            .find(|(folder, _)| it.saved.folder == Some(*folder));
        let name = match folder {
            Some((_, path)) if has_namesake(&it.saved.name) => {
                format!("{} ({path})", it.saved.name).into()
            }
            Some(_) | None => it.face.name.clone(),
        };
        Tickable {
            id: it.id,
            face: ConnectionFace {
                name,
                ..it.face.clone()
            },
        }
    });
    rows.collect()
}

impl Focusable for Ticks {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Ticks {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let rows = cx.processor(|ticks, range: Range<usize>, window, cx| {
            let shown = ticks.rows.get(range).unwrap_or(&[]).iter();
            let last = ticks.rows.last().map(|row| row.id);
            let tokens = cx.tokens();
            let line = |row: &Tickable| match ticks.place {
                Place::Question if Some(row.id) != last => tokens.line,
                Place::Question | Place::Panel => transparent_black(),
            };
            let rows = shown.map(|row| {
                let line = line(row);
                let row = ticks.row(row, (&*window, &*cx));
                div()
                    .h(ROW_HEIGHT)
                    .w_full()
                    .border_b_1()
                    .border_color(line)
                    .child(row)
            });
            rows.collect::<Vec<_>>()
        });
        let list = uniform_list("connections", self.rows.len(), rows)
            .track_scroll(&self.scroll)
            .size_full();
        // A list has no place in what a screen reader gets, so it cannot have the keyboard there.
        div()
            .id("ticks")
            .role(Role::Group)
            .aria_label(CONNECTIONS)
            .track_focus(&self.focus.clone().tab_stop(true))
            .key_context(TICKS_CONTEXT)
            .on_action(cx.listener(|ticks, _: &SelectPrevious, _, cx| {
                ticks.step(Step::Previous, cx);
            }))
            .on_action(cx.listener(|ticks, _: &SelectNext, _, cx| ticks.step(Step::Next, cx)))
            .on_action(cx.listener(|ticks, _: &Act, _, cx| ticks.tick_selected(cx)))
            .debug_selector(|| "ticks".to_owned())
            .size_full()
            .child(list)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_world::outline::tree;

    const OUTLINE: &str = "
Shop/
  prod
  shop
Activity/
  shop
staging
";

    fn names(place: Place) -> Vec<String> {
        let mut tree = tree(OUTLINE);
        for connection in &mut tree.connections {
            connection.environment = match &*connection.saved.name {
                "prod" => Environment::Production,
                "staging" => Environment::Staging,
                _ => Environment::Development,
            };
        }
        let rows = tickables((&tree, place));
        rows.iter().map(|row| row.face.name.to_string()).collect()
    }

    #[test]
    fn names_that_look_the_same_say_their_folder() {
        assert_eq!(
            names(Place::Panel),
            ["prod", "shop (Shop)", "shop (Activity)", "staging"]
        );
    }

    #[test]
    fn connections_out_of_view_are_told() {
        assert_eq!(list_of((5, 5)), CONNECTIONS);
        assert!(list_of((6, 5)).contains(" 6"));
    }

    #[test]
    fn a_question_starts_with_what_is_harmless() {
        assert_eq!(
            names(Place::Question),
            ["shop (Shop)", "shop (Activity)", "staging", "prod"]
        );
    }
}
