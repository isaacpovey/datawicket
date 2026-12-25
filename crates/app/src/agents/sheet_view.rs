use std::path::Path;

use datawicket_core::agent::{AgentIdentity, Caller};
use datawicket_runtime::ConsentVerdict;
use datawicket_ui::{
    ActiveTokens, Availability, Button, ButtonKind, KeyValueList, Tokens, code_text, read_as, title,
};
use gpui::{
    Context, Div, FontWeight, InteractiveElement, IntoElement, ParentElement, Render, Stateful,
    StatefulInteractiveElement, Styled, Text, Window, accesskit::Role, div, prelude::FluentBuilder,
    px, text,
};

use super::{
    NotNow, SHEET_CONTEXT,
    identity::{agent_tile, identity_line},
    sheet::{ConnectSheet, Paths, Stage},
    ticks::{CONNECTIONS, list_of},
    visible::{shortened, visible_path},
    words::{
        about, chose_its_name, identity_in_full, in_quotes, name_of, reach_of, signed_as,
        stays_connected, ticked_out_of,
    },
};
use crate::actions::shortcut_in;

/// Rows before the list of connections scrolls.
const MOST_ROWS: usize = 5;
/// More than almost every path, and still a few lines.
const LONGEST_PATH: usize = 160;
const PROGRAM: &str = "Program";
const SCRIPT: &str = "Script";

impl ConnectSheet {
    fn who(&self, cx: &Context<Self>) -> Div {
        let caller = &self.question.caller;
        let (started_by, read) = match &caller.started_by {
            Some(app) => {
                let app = in_quotes(app);
                (
                    format!("{app}, not checked"),
                    format!("Started by, not checked: {app}"),
                )
            }
            None => ("Not known".to_owned(), "Started by: not known".to_owned()),
        };
        let started_by = div().w_full().child(started_by);
        let facts = KeyValueList::default()
            .row("Started by", read_as(("started by", read), started_by))
            .row(PROGRAM, self.path((PROGRAM, &caller.path), cx));
        let facts = match &caller.identity {
            AgentIdentity::Verified { team, identifier } => {
                let signed_as = signed_as((identifier, team));
                let read = format!("Signed as: {signed_as}");
                let shown = code_text(signed_as).w_full();
                facts.row("Signed as", read_as(("signed as", read), shown))
            }
            AgentIdentity::Unverified {
                script: Some(script),
                ..
            } => facts.row(SCRIPT, self.path((SCRIPT, &script.path), cx)),
            AgentIdentity::Unverified { script: None, .. } => facts,
        };
        div()
            .child(
                div()
                    .px(px(24.))
                    .pb(px(12.))
                    .flex()
                    .gap(px(12.))
                    .child(agent_tile(cx.tokens()))
                    .child(name_and_identity(caller, cx.tokens())),
            )
            .child(div().px(px(8.)).child(facts))
    }

    fn path(&self, (label, path): (&'static str, &Path), cx: &Context<Self>) -> Stateful<Div> {
        let whole = visible_path(path, &self.services.home);
        let short = shortened(&whole, LONGEST_PATH);
        let is_cut = short != whole;
        let (shown, button) = match self.paths {
            Paths::Shortened => (short, "Show all of it"),
            Paths::InFull => (whole, "Show less"),
        };
        let read = format!("{label}: {shown}");
        div()
            .id(label)
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .items_start()
            .child(read_as(("path", read), code_text(shown).w_full()))
            .when(is_cut, |lines| {
                lines.child(
                    Button::new(button)
                        .kind(ButtonKind::Quiet)
                        .on_click(cx.listener(|sheet, _, _, cx| {
                            sheet.paths = match sheet.paths {
                                Paths::Shortened => Paths::InFull,
                                Paths::InFull => Paths::Shortened,
                            };
                            cx.notify();
                        })),
                )
            })
    }

    fn connections(&self, cx: &Context<Self>) -> Div {
        let tokens = cx.tokens();
        let ticks = self.ticks.read(cx);
        let list = match ticks.is_empty() {
            true => div()
                .text_color(tokens.muted)
                .child(text!("There are none yet.")),
            false => div()
                .h(ticks.height(MOST_ROWS) + px(2.))
                .border_1()
                .border_color(tokens.line)
                .rounded(px(8.))
                .child(self.ticks.clone()),
        };
        div()
            .px(px(24.))
            .py(px(16.))
            .flex()
            .flex_col()
            .gap(px(8.))
            .border_t_1()
            .border_color(tokens.line)
            .child(read_as(
                ("connections", list_of((ticks.len(), MOST_ROWS))),
                div().font_weight(FontWeight::MEDIUM).child(CONNECTIONS),
            ))
            .child(list)
    }

    /// What Allow does. Beside the buttons, so that no long path pushes it out of view.
    fn meaning_of_allow(&self, cx: &Context<Self>) -> Div {
        let tokens = cx.tokens();
        let ticked = ticked_out_of((self.ticked.len(), self.ticks.read(cx).len()));
        let (meaning, color) = match self.meaning(cx) {
            Ok(meaning) => (format!("{ticked} {meaning}"), tokens.muted),
            Err(reason) => (reason, tokens.amber),
        };
        div()
            .px(px(24.))
            .pt(px(14.))
            .flex()
            .flex_col()
            .gap(px(4.))
            .border_t_1()
            .border_color(tokens.line)
            .child(small(text!(meaning)).text_color(color))
            .child(small(text!(reach_of(&self.question.caller.identity))).text_color(tokens.muted))
    }

    fn answers(&self, (window, cx): (&Window, &Context<Self>)) -> Div {
        let tokens = cx.tokens();
        let identity = &self.question.caller.identity;
        let is_open = self.stage == Stage::Open;
        let looks_open = self.presses.looks_open(cx.background_executor().now());
        let button = |label: &'static str, is_available| {
            let button = Button::new(label)
                .debug_selector(|| label.to_owned())
                .availability(match is_available {
                    true => Availability::Available,
                    false => Availability::Unavailable,
                });
            // Still a button, or the keyboard would lose its place.
            button.when(is_available && !looks_open, |button| button.opacity(0.5))
        };
        let not_now = button("Not now", is_open)
            .kind(ButtonKind::Quiet)
            .on_click(cx.listener(|sheet, _, _, cx| sheet.put_aside(cx)));
        let not_now = match shortcut_in(&self.focus, &NotNow, window) {
            Some(shortcut) => not_now.shortcut(shortcut),
            None => not_now,
        };
        let block = button("Block", is_open)
            .on_click(cx.listener(|sheet, _, _, cx| sheet.answer(ConsentVerdict::Block, cx)));
        let allow = button("Allow", is_open && self.meaning(cx).is_ok())
            .on_click(cx.listener(|sheet, _, _, cx| sheet.allow(cx)));
        let allow = match identity {
            AgentIdentity::Verified { .. } => allow.kind(ButtonKind::Primary),
            AgentIdentity::Unverified { .. } => allow,
        };
        div()
            .px(px(24.))
            .pt(px(12.))
            .pb(px(16.))
            .flex()
            .items_center()
            .gap(px(8.))
            .child(
                small(text!(stays_connected(identity)))
                    .flex_1()
                    .min_w_0()
                    .text_color(tokens.dim),
            )
            .child(not_now)
            .child(block)
            .child(allow)
    }
}

impl Render for ConnectSheet {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Caller { identity, name, .. } = &self.question.caller;
        let asks = about((identity, name), |who| {
            format!("Let {who} use your databases?")
        });
        let read = [Some(asks.read), asks.name];
        let read = read.into_iter().flatten().collect::<Vec<_>>().join(" ");
        div()
            .id("connect sheet")
            .role(Role::Dialog)
            .aria_label(read.clone())
            .track_focus(&self.focus)
            .key_context(SHEET_CONTEXT)
            // Before the buttons do, also those that are off.
            .capture_any_mouse_down(cx.listener(|sheet, _, _, cx| sheet.pressed(cx)))
            .on_action(cx.listener(|sheet, _: &NotNow, _, cx| sheet.put_aside(cx)))
            .size_full()
            .flex()
            .flex_col()
            .text_size(px(13.))
            .line_height(px(20.))
            .child(
                div()
                    .id("what it asks")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(read_as(
                        ("who asks", read),
                        title(asks.shown).px(px(24.)).pt(px(24.)).pb(px(16.)),
                    ))
                    .child(self.who(cx))
                    .child(self.connections(cx)),
            )
            .child(self.meaning_of_allow(cx))
            .child(self.answers((window, cx)))
    }
}

fn small(text: Text) -> Div {
    div().text_size(px(12.)).line_height(px(18.)).child(text)
}

fn name_and_identity(caller: &Caller, tokens: &Tokens) -> Div {
    let Caller {
        identity,
        name,
        signer,
        ..
    } = caller;
    let own_name = chose_its_name(identity).then(|| {
        div()
            .text_size(px(12.))
            .text_color(tokens.dim)
            .child(text!("Any program can use this name"))
    });
    let name = name_of((identity, name));
    let read = format!("Name: {name}");
    let name = div()
        .max_w_full()
        .font_weight(FontWeight::MEDIUM)
        .child(name);
    let checked = identity_in_full((identity, signer.as_deref()));
    div()
        .flex_1()
        .min_w_0()
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_baseline()
                .gap_x(px(8.))
                .child(read_as(("name", read), name))
                .children(own_name),
        )
        .child(read_as(
            ("identity", checked.clone()),
            identity_line((identity, checked), tokens),
        ))
}
