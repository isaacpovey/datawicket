use std::collections::BTreeSet;

use datawicket_core::{
    APP_NAME,
    catalog::{ObjectKind, ObjectRef},
    engine::Returns,
    operation::{Risk, Trait},
};
use datawicket_runtime::{AskedOperation, Extent, Known, OperationPreview, Sample};
use datawicket_ui::{
    ActiveTokens, CONTROL_HEIGHT, CONTROL_RADIUS, ConnectionLabel, Pill, Tokens, Tone, code_text,
    title,
};
use gpui::{
    AnyElement, App, Context, Div, Entity, FontWeight, InteractiveElement, IntoElement,
    ParentElement, Render, Stateful, StatefulInteractiveElement, Styled, Window, accesskit::Role,
    div, list, px,
};
use time::OffsetDateTime;

use super::{
    Reject, RunOnce, ScrollBack, ScrollOn, agent_of,
    parts::Part,
    preview_table::{kind_of, preview_table},
    request::{Choice, Request, Stage},
    returns_of, task_of,
    titles::Listing,
    words::{OUT_OF_DATE, Reach, Why, database, plain, reach_of, risk_word, time_left, why},
};
use crate::{
    agents::{quoted_in_full, visible},
    console::danger_of,
    search_list::Step,
};

impl Request {
    fn returns(&self) -> Returns {
        returns_of(&self.question, &self.services)
    }

    fn heading(&self, cx: &App) -> Div {
        let question = &self.question;
        let task = task_of(question, &self.services);
        let tokens = cx.tokens();
        let connection = self.face().cloned().map(|face| {
            div()
                .h(CONTROL_HEIGHT)
                .px(px(10.))
                .flex()
                .items_center()
                .rounded(CONTROL_RADIUS)
                .border_1()
                .border_color(tokens.strong_line)
                .child(ConnectionLabel::new("connection", face))
        });
        let tone = match question.risk {
            Risk::Read => Tone::Neutral,
            Risk::Change => Tone::Warning,
            Risk::High => Tone::Danger,
        };
        let left = (question.expires_at, OffsetDateTime::now_utc());
        let left = match self.stage {
            Stage::Waiting | Stage::Answering => Some(format!("Expires in {}", time_left(left))),
            Stage::NotWaiting | Stage::Ended(_) => None,
        };
        div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(10.))
                    .children(connection)
                    .child(Pill::new(risk_word(question.risk)).tone(tone))
                    .child(div().flex_1())
                    .children(left.map(|left| div().text_color(tokens.dim).child(left))),
            )
            .child(title(format!("{} wants to {task}", agent_of(question))))
            .child(self.reason(tokens))
    }

    /// The agent wrote it, so it must not look like something that DataWicket says.
    fn reason(&self, tokens: &Tokens) -> Div {
        let reason = &self.question.request.reason;
        let words = match reason.trim().is_empty() {
            true => "It gave no reason.".to_owned(),
            false => format!("Reason it gave: {}", quoted_in_full(reason)),
        };
        div().text_color(tokens.muted).child(words)
    }

    fn why(&self, cx: &App) -> Div {
        let question = &self.question;
        let connection = visible(&question.request.connection.name);
        match why((question.why, &connection, self.levels(cx))) {
            Why::Other(words) => div().child(words),
            Why::SetTo(words) => div().flex().flex_wrap().gap(px(4.)).child(words).child(
                div()
                    .text_color(cx.tokens().amber)
                    .font_weight(FontWeight::MEDIUM)
                    .child("Ask"),
            ),
        }
    }

    fn facts(&self, cx: &App) -> Div {
        let tokens = cx.tokens();
        let connection = &self.question.request.connection;
        let engine = self.services.engines.find(&connection.engine);
        let database = engine.and_then(|it| database((connection, it.descriptor().databases)));
        let user = connection.target.user.as_deref().map(visible);
        let named = |label, name: Option<String>| Some((label, code_text(name?)));
        let facts = self.about_the_only_one(tokens).into_iter().chain(
            [
                named("Database", database),
                named("Runs as", user),
                Some(("Why it asked", self.why(cx))),
            ]
            .into_iter()
            .flatten(),
        );
        let facts = facts.map(|(label, value)| {
            div()
                .debug_selector(|| label.to_owned())
                .max_w_full()
                .child(div().text_color(tokens.dim).child(label))
                .child(value.min_w_0())
        });
        div()
            .flex()
            .flex_wrap()
            .gap_x(px(32.))
            .gap_y(px(12.))
            .children(facts)
    }

    /// Nothing when there are several operations, or the only one is a guess.
    fn about_the_only_one(&self, tokens: &Tokens) -> Vec<(&'static str, Div)> {
        let mut known = self
            .question
            .operations
            .iter()
            .filter(|asked| asked.known == Known::FromTheSource);
        let (Some(only), None, Listing::Everything) =
            (known.next(), known.next(), Listing::of(&self.question))
        else {
            return vec![];
        };
        let reach = (self.reach_label(), self.reach((only, tokens)));
        let objects = objects(&only.operation.objects);
        let objects = objects.map(|(label, names)| (label, code_text(names)));
        let dangers = dangers(&only.operation.traits);
        let dangers = dangers.map(|danger| ("Take care", div().child(danger)));
        [reach].into_iter().chain(objects).chain(dangers).collect()
    }

    fn reach_label(&self) -> &'static str {
        match self.returns() {
            Returns::Rows => "Rows matched",
            Returns::Documents => "Matched",
        }
    }

    fn reach(&self, (asked, tokens): (&AskedOperation, &Tokens)) -> Div {
        match reach_of(&asked.preview, self.returns()) {
            Reach::Known(words) => div().child(words),
            Reach::NotKnown(words) => div().text_color(tokens.muted).child(words),
            Reach::Failed(words) => div().min_w_0().text_color(tokens.amber).child(words),
            Reach::Old(words) => div()
                .child(div().text_color(tokens.amber).child(OUT_OF_DATE))
                .child(div().text_color(tokens.dim).child(words)),
        }
    }

    /// What is known about a script as a whole.
    fn script(&self, tokens: &Tokens) -> Div {
        let guess = "This script may do more or less than this. What it changes is only known when \
                     it runs.";
        let warning = |words| div().text_color(tokens.amber).child(words);
        let script = self.question.operations.first();
        let reach = script.map(|script| {
            div()
                .debug_selector(|| "script".to_owned())
                .flex()
                .gap(px(10.))
                .child(
                    div()
                        .flex_none()
                        .text_color(tokens.dim)
                        .child(self.reach_label()),
                )
                .child(self.reach((script, tokens)))
        });
        let dangers = self.texts.first().map(|text| text.dangers.as_slice());
        let dangers = dangers.unwrap_or_default().iter().copied();
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(warning(guess))
            .children(reach)
            .children(
                dangers.map(|danger| {
                    warning(danger).debug_selector(|| "danger of the script".to_owned())
                }),
            )
    }

    fn operation(&self, place: usize, tokens: &Tokens) -> Option<Div> {
        let asked = self.question.operations.get(place)?;
        let text = self.texts.get(place)?;
        let reach = match asked.extent {
            Extent::Whole => Some(self.reach((asked, tokens))),
            Extent::Cut | Extent::Named => None,
        };
        let warnings = text.missing.into_iter().map(div_of);
        let dangers = text.dangers.iter().copied().map(div_of);
        let source = text.source.clone();
        Some(
            div()
                .debug_selector(|| format!("operation {place}"))
                .pl(px(12.))
                .border_l_2()
                .border_color(tokens.strong_line)
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_x(px(10.))
                        .child(code_text(div().child(text.summary.clone())).min_w_0())
                        .child(
                            div()
                                .text_color(tokens.dim)
                                .child(risk_word(asked.operation.risk)),
                        ),
                )
                .children(
                    source.map(|source| code_text(div().child(source)).text_color(tokens.muted)),
                )
                .children(warnings.map(|it| it.text_color(tokens.amber)))
                .children(reach)
                .children(dangers.map(|it| it.text_color(tokens.amber))),
        )
    }

    fn preview(&self, place: usize, cx: &App) -> Option<Div> {
        let asked = self.question.operations.get(place)?;
        let OperationPreview::Ready(counted) = &asked.preview else {
            return None;
        };
        let muted = cx.tokens().muted;
        let rows = match counted.sample {
            Sample::TooLarge => div()
                .text_color(muted)
                .child("The rows it reaches are too large to show here."),
            Sample::Shown => {
                let kind = kind_of((&asked.operation.summary, &counted.preview))?;
                preview_table((kind, &counted.preview), cx)
            }
        };
        let name = (self.question.operations.len() > 1).then(|| self.texts.get(place));
        let name = name.flatten().map(|text| text.summary.clone());
        Some(
            div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .children(name.map(|name| code_text(div().child(name)).text_color(muted)))
                .child(rows),
        )
    }

    fn part(&self, index: usize, cx: &Context<Self>) -> AnyElement {
        let tokens = cx.tokens();
        let row = |above: f32| div().pt(px(above));
        let part = self.parts.get(index);
        let row = match part {
            None => row(0.),
            Some(Part::Heading) => row(0.)
                .debug_selector(|| "heading".to_owned())
                .child(self.heading(cx)),
            Some(Part::Ending) => row(16.).children(match &self.stage {
                Stage::Ended(ending) => Some(ending.view(cx)),
                Stage::Waiting | Stage::Answering | Stage::NotWaiting => None,
            }),
            Some(Part::Source) => row(16.).child(
                div()
                    .debug_selector(|| "source".to_owned())
                    .child(self.source.clone()),
            ),
            Some(Part::Facts) => row(16.).child(self.facts(cx)),
            Some(Part::Script) => row(16.).child(self.script(tokens)),
            Some(Part::Title(title)) => row(16.)
                .font_weight(FontWeight::SEMIBOLD)
                .child(title.clone()),
            Some(Part::Operation(place)) => row(8.).children(self.operation(*place, tokens)),
            Some(Part::Preview(place)) => row(16.).children(self.preview(*place, cx)),
            Some(Part::Link) => row(16.).flex().child(self.open_in_main_window(cx)),
        };
        row.into_any_element()
    }

    fn open_in_main_window(&self, cx: &Context<Self>) -> Stateful<Div> {
        div()
            .id("open in the main window")
            .role(Role::Link)
            .flex_none()
            .cursor_pointer()
            .text_color(cx.tokens().accent)
            .child(format!("Open in {APP_NAME}"))
            .on_click(cx.listener(|request, _, window, cx| {
                super::show_in_main_window(request.id(), cx);
                window.remove_window();
            }))
    }
}

fn div_of(words: &'static str) -> Div {
    div().child(words)
}

pub fn dangers(traits: &BTreeSet<Trait>) -> impl Iterator<Item = &'static str> {
    traits.iter().copied().map(danger_of)
}

/// Without the database, which has a row of its own.
fn objects(objects: &[ObjectRef]) -> Option<(&'static str, String)> {
    let label = match objects {
        [] => return None,
        [only] if only.kind == ObjectKind::Table => "Table",
        [_, ..] => "Uses",
    };
    let names = objects.iter().map(|object| match object.path.as_slice() {
        [_, inside @ ..] if !inside.is_empty() => inside.join("."),
        path => path.join("."),
    });
    Some((label, plain(&names.collect::<Vec<_>>().join(", "))))
}

impl Render for Request {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.look_above((window, cx));
        let room = self.list.viewport_bounds().size.height;
        self.source.update(cx, |source, _| source.fit(room));
        let part = cx.processor(|request: &mut Self, index, _, cx| request.part(index, cx));
        let line = cx.tokens().line;
        let footer = self.footer((window, cx)).map(|footer| {
            div()
                // A click that began on the buttons of another question ends with them.
                .id(("answers", cx.entity_id()))
                .px(px(24.))
                .py(px(14.))
                .border_t_1()
                .border_color(line)
                .child(footer)
        });
        div()
            .id("request")
            .role(Role::Group)
            .aria_label("What an agent asks for")
            .size_full()
            .flex()
            .flex_col()
            .text_size(px(13.))
            .line_height(px(20.))
            .child(
                div().flex_1().min_h_0().child(
                    list(self.list.clone(), part)
                        .size_full()
                        .px(px(24.))
                        .py(px(20.)),
                ),
            )
            .children(footer)
    }
}

/// Everything that is pressed in `element` reaches the request, wherever the keyboard is in it.
pub fn with_keys(element: Div, request: &Entity<Request>) -> Div {
    let update = |act: fn(&mut Request, (&mut Window, &mut Context<Request>))| {
        let request = request.clone();
        move |window: &mut Window, cx: &mut App| {
            request.update(cx, |request, cx| act(request, (window, cx)));
        }
    };
    let press = update(|request, (_, cx)| request.press(cx));
    let run = update(|request, keyboard| request.choose_by_key(Choice::RunOnce, keyboard));
    let reject = update(|request, keyboard| request.choose_by_key(Choice::Reject, keyboard));
    let on = update(|request, (_, cx)| request.scroll_by(Step::Next, cx));
    let back = update(|request, (_, cx)| request.scroll_by(Step::Previous, cx));
    element
        .capture_any_mouse_down(move |_, window, cx| press(window, cx))
        .on_action(move |_: &RunOnce, window, cx| run(window, cx))
        .on_action(move |_: &Reject, window, cx| reject(window, cx))
        .on_action(move |_: &ScrollOn, window, cx| on(window, cx))
        .on_action(move |_: &ScrollBack, window, cx| back(window, cx))
}
