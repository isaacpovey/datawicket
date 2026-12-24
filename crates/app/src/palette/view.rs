use std::ops::Range;

use datawicket_ui::{ActiveTokens, EnvironmentTag, Icon, IconName};
use gpui::{
    AnyElement, App, Context, Div, FontWeight, HighlightStyle, InteractiveElement, IntoElement,
    ParentElement, Pixels, Render, SharedString, Stateful, StatefulInteractiveElement, Styled,
    StyledText, Window, accesskit::Role, div, prelude::FluentBuilder, px, relative, uniform_list,
};
use gpui_component::input::Input;

use super::{
    LookFor, OpenAs, Palette, PaletteEvent, Shown, commands::Command, search::Detail, ways::Way,
};
use crate::{
    actions::OpenStructure,
    search_list::{
        Leave, OpenInConsole, OpenSelected, SelectNext, SelectPrevious, Step, key_context,
    },
};

const WIDTH: Pixels = px(640.);
const ROW_HEIGHT: Pixels = px(36.);
const ROWS_SHOWN: u16 = 8;
const PADDING: Pixels = px(6.);

/// What a row shows.
struct Face {
    icon: Option<Icon>,
    name: SharedString,
    matched: Vec<Range<usize>>,
    detail: Div,
    /// At the far end.
    keys: Option<SharedString>,
}

impl Palette {
    fn face(&self, position: usize) -> Option<Face> {
        let is_selected = position == self.cursor.position();
        match &self.shown {
            Shown::Nothing => None,
            Shown::Found(found) => {
                let found = found.get(position)?;
                Some(Face {
                    icon: Some(found.label.icon),
                    name: found.label.name.clone(),
                    matched: found.matched.clone(),
                    detail: detail(&found.label.detail),
                    keys: is_selected.then(|| "↵".into()),
                })
            }
            Shown::Commands(found) => {
                let found = found.get(position)?;
                let Command { name, shortcut, .. } = &found.command;
                Some(Face {
                    icon: None,
                    name: name.clone(),
                    matched: found.matched.clone(),
                    detail: div(),
                    keys: shortcut.clone(),
                })
            }
        }
    }

    fn row(&self, position: usize, cx: &Context<Self>) -> Option<Stateful<Div>> {
        let tokens = cx.tokens();
        let is_selected = position == self.cursor.position();
        let Face {
            icon,
            name,
            matched,
            detail,
            keys,
        } = self.face(position)?;
        let icon = icon.map(|icon| {
            let place = div().w(px(16.)).flex_none().flex().justify_center();
            place.text_color(tokens.muted).child(icon)
        });
        let keys = keys.map(|keys| {
            let place = div().ml_auto().flex_none().text_size(px(12.));
            place.text_color(tokens.dim).child(keys)
        });
        Some(
            div()
                .id(position)
                .role(Role::ListBoxOption)
                .aria_label(name.clone())
                .aria_selected(is_selected)
                .w_full()
                .h(ROW_HEIGHT)
                .px(px(12.))
                .flex()
                .items_center()
                .gap(px(10.))
                .rounded(px(6.))
                .map(|row| match is_selected {
                    true => row.bg(tokens.selected),
                    false => row.hover(|style| style.bg(tokens.hover)),
                })
                .on_click(cx.listener(move |palette, _, _, cx| palette.choose(position, cx)))
                .children(icon)
                .child(div().min_w_0().truncate().child(pointed_out(name, matched)))
                .child(
                    // A long query is cut short sooner than the name of its connection.
                    detail
                        .flex_shrink_0()
                        .max_w(relative(0.5))
                        .text_color(tokens.dim),
                )
                .children(keys),
        )
    }

    fn list(&self, cx: &mut Context<Self>) -> AnyElement {
        let rows = self.rows();
        if rows == 0 {
            return self.no_rows(cx);
        }
        let shown = rows.try_into().unwrap_or(ROWS_SHOWN).min(ROWS_SHOWN);
        let list = cx.processor(|palette, range: Range<usize>, _, cx| {
            range
                .filter_map(|position| palette.row(position, cx))
                .collect::<Vec<_>>()
        });
        div()
            .p(PADDING)
            .child(
                uniform_list("results", rows, list)
                    .track_scroll(&self.cursor.scroll)
                    .w_full()
                    .h(ROW_HEIGHT * f32::from(shown)),
            )
            .into_any_element()
    }

    fn no_rows(&self, cx: &App) -> AnyElement {
        let has_connections = !self.services.known.read(cx).tree.is_empty();
        let words = match (&self.shown, has_connections) {
            // Sooner than anybody can read.
            (Shown::Nothing, _) => "",
            (Shown::Commands(_), _) => "No command has that name",
            (Shown::Found(_), true) => "Nothing found",
            (Shown::Found(_), false) => "Nothing to search yet. Add a connection first.",
        };
        div()
            .h(ROW_HEIGHT + PADDING * 2.)
            .px(px(18.))
            .flex()
            .items_center()
            .text_color(cx.tokens().dim)
            .child(words)
            .into_any_element()
    }

    fn footer(&self, cx: &App) -> Div {
        let tokens = cx.tokens();
        let ways = match &self.shown {
            Shown::Nothing => Vec::new(),
            Shown::Commands(commands) if commands.is_empty() => Vec::new(),
            Shown::Commands(_) => vec!["↵ run".to_owned()],
            Shown::Found(found) => {
                let selected = found.get(self.cursor.position());
                let ways = selected.map(|found| self.ways(&found.target));
                let hint = |way: Way| match way.open_as {
                    OpenAs::Usual => format!("↵ {}", way.label),
                    OpenAs::Console => format!("⌘↵ {}", way.label),
                    OpenAs::Structure => format!("⌥↵ {}", way.label),
                };
                ways.into_iter().flatten().map(hint).collect()
            }
        };
        let hint = match (&self.look_for, &self.shown) {
            (LookFor::Everything { .. }, Shown::Nothing | Shown::Found(_)) => {
                Some("Type > for commands")
            }
            (LookFor::Everything { .. }, Shown::Commands(_)) | (LookFor::ConnectionFor(_), _) => {
                None
            }
        };
        div()
            .h(px(36.))
            .px(px(16.))
            .flex()
            .items_center()
            .gap(px(14.))
            .border_t_1()
            .border_color(tokens.line)
            .text_size(px(12.))
            .text_color(tokens.muted)
            .children(ways)
            .child(div().flex_1())
            .children(hint)
    }

    fn search_row(&self, cx: &App) -> Div {
        let tokens = cx.tokens();
        div()
            .h(px(52.))
            .px(px(18.))
            .flex()
            .items_center()
            .gap(px(8.))
            .border_b_1()
            .border_color(tokens.line)
            .child(
                div()
                    .text_color(tokens.muted)
                    .child(Icon::from(IconName::Search)),
            )
            .child(
                Input::new(&self.input)
                    .appearance(false)
                    .aria_label("Search or jump to")
                    .px(px(0.))
                    .text_size(px(15.)),
            )
    }
}

fn pointed_out(name: SharedString, matched: Vec<Range<usize>>) -> StyledText {
    let bold = HighlightStyle {
        font_weight: Some(FontWeight::MEDIUM),
        ..HighlightStyle::default()
    };
    StyledText::new(name).with_highlights(matched.into_iter().map(|range| (range, bold)))
}

fn detail(Detail { words, environment }: &Detail) -> Div {
    let words = words.clone();
    div()
        .min_w_0()
        .flex()
        .items_center()
        .gap(px(10.))
        .children(words.map(|words| div().min_w_0().truncate().child(words)))
        .children(environment.map(EnvironmentTag))
}

impl Render for Palette {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tokens = cx.tokens();
        div()
            .key_context(key_context(&self.input.read(cx).value()))
            .on_action(cx.listener(|palette, _: &SelectPrevious, _, cx| {
                palette.step(Step::Previous, cx);
            }))
            .on_action(cx.listener(|palette, _: &SelectNext, _, cx| {
                palette.step(Step::Next, cx);
            }))
            .on_action(cx.listener(|palette, _: &OpenSelected, _, cx| {
                palette.open_selected(OpenAs::Usual, cx);
            }))
            .on_action(cx.listener(|palette, _: &OpenInConsole, _, cx| {
                palette.open_selected(OpenAs::Console, cx);
            }))
            .on_action(cx.listener(|palette, _: &OpenStructure, _, cx| {
                palette.open_selected(OpenAs::Structure, cx);
            }))
            .on_action(cx.listener(|_, _: &Leave, _, cx| cx.emit(PaletteEvent::Leave)))
            .on_mouse_down_out(cx.listener(|_, _, _, cx| cx.emit(PaletteEvent::Leave)))
            .occlude()
            .w(WIDTH)
            .max_w_full()
            .bg(tokens.popover)
            .border_1()
            .border_color(tokens.strong_line)
            .rounded(px(9.))
            .shadow(tokens.popover_shadow.to_vec())
            .child(self.search_row(cx))
            .child(self.list(cx))
            .child(self.footer(cx))
    }
}
