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
    read_as, title,
};
use gpui::{
    AnyElement, App, Context, Div, Entity, FontWeight, InteractiveElement, IntoElement,
    ParentElement, Pixels, Render, Stateful, StatefulInteractiveElement, Styled, Text, Window,
    accesskit::{Action, Role},
    div, list, px, text,
};
use time::OffsetDateTime;

use super::{
    Reject, RunOnce, ScrollBack, ScrollOn,
    out_of_view::Side,
    parts::Part,
    preview_table::{kind_of, preview_table},
    request::{Choice, Request, Stage},
    returns_of, task_of,
    titles::Listing,
    words::{
        ASK, OUT_OF_DATE, Reach, Why, database, minutes_left, plain, reach_of, risk_word,
        time_left, why,
    },
};
use crate::{
    agents::{about, quoted_in_full, visible},
    console::danger_of,
    search_list::Step,
};

const MARGIN: Pixels = px(20.);

impl Request {
    fn returns(&self) -> Returns {
        returns_of(&self.question, &self.services)
    }

    fn connection(&self, tokens: &Tokens) -> Option<Stateful<Div>> {
        self.face().cloned().map(|face| {
            let words = format!("Connection: {}", face.in_words());
            let shown = div()
                .h(CONTROL_HEIGHT)
                .px(px(10.))
                .flex()
                .items_center()
                .rounded(CONTROL_RADIUS)
                .border_1()
                .border_color(tokens.strong_line)
                .child(ConnectionLabel::new("connection", face));
            read_as(("the connection", words), shown)
        })
    }

    fn heading(&self, cx: &App) -> Div {
        let question = &self.question;
        let task = task_of(question, &self.services);
        let tokens = cx.tokens();
        let tone = match question.risk {
            Risk::Read => Tone::Neutral,
            Risk::Change => Tone::Warning,
            Risk::High => Tone::Danger,
        };
        let risk = risk_word(question.risk);
        let risk_pill = div().flex_none().child(Pill::new(risk).tone(tone));
        let left = (question.expires_at, OffsetDateTime::now_utc());
        let expires = |left: String| format!("Expires in {left}");
        let left = match self.stage {
            Stage::Waiting | Stage::Answering => Some(read_as(
                ("time left", expires(minutes_left(left))),
                div().text_color(tokens.dim).child(expires(time_left(left))),
            )),
            Stage::NotWaiting | Stage::Ended(_) => None,
        };
        let caller = &question.request.caller;
        let asks = about((&caller.identity, &caller.name), |who| {
            format!("{who} wants to {task}")
        });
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
                    .children(self.connection(tokens))
                    .child(read_as(("risk", risk), risk_pill))
                    .child(div().flex_1())
                    .children(left),
            )
            .child(
                // The task holds names from the statement, which could pass for the agent's.
                div()
                    .children(asks.name.map(|name| read_as(("agent", name), div())))
                    .child(read_as(("who asks", asks.read), title(asks.shown))),
            )
            .child(self.reason(tokens))
    }

    /// The agent wrote it, so it must not look like something that DataWicket says.
    fn reason(&self, tokens: &Tokens) -> Div {
        let reason = &self.question.request.reason;
        let words = match reason.trim().is_empty() {
            true => "It gave no reason.".to_owned(),
            false => format!("Reason it gave: {}", quoted_in_full(reason)),
        };
        div().text_color(tokens.muted).child(text!(words))
    }

    fn why(&self, cx: &App) -> Fact {
        let question = &self.question;
        let connection = visible(&question.request.connection.name);
        let why = why((question.why, &connection, self.levels(cx)));
        let words = why.in_words();
        let value = match why {
            Why::Other(words) => div().child(words),
            Why::SetTo(words) => div().flex().flex_wrap().gap(px(4.)).child(words).child(
                div()
                    .text_color(cx.tokens().amber)
                    .font_weight(FontWeight::MEDIUM)
                    .child(ASK),
            ),
        };
        Fact {
            label: "Why it asked",
            words,
            value,
        }
    }

    fn facts(&self, cx: &App) -> Div {
        let tokens = cx.tokens();
        let connection = &self.question.request.connection;
        let engine = self.services.engines.find(&connection.engine);
        let database = engine.and_then(|it| database((connection, it.descriptor().databases)));
        let user = connection.target.user.as_deref().map(visible);
        let named = |label, name: Option<String>| Some(Fact::named((label, name?)));
        let facts = self.about_the_only_one(tokens).into_iter().chain(
            [
                named("Database", database),
                named("Runs as", user),
                Some(self.why(cx)),
            ]
            .into_iter()
            .flatten(),
        );
        let facts = facts.enumerate().map(|(index, fact)| {
            let Fact {
                label,
                words,
                value,
            } = fact;
            let shown = div()
                .debug_selector(|| label.to_owned())
                .max_w_full()
                .child(div().text_color(tokens.dim).child(label))
                .child(value.min_w_0());
            read_as((("fact", index), format!("{label}: {words}")), shown)
        });
        div()
            .flex()
            .flex_wrap()
            .gap_x(px(32.))
            .gap_y(px(12.))
            .children(facts)
    }

    /// Nothing when there are several operations, or the only one is a guess.
    fn about_the_only_one(&self, tokens: &Tokens) -> Vec<Fact> {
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
        let reach = reach_of(&only.preview, self.returns());
        let reach = Fact {
            label: self.reach_label(),
            words: reach.in_words(),
            value: reach_view(reach, tokens),
        };
        let objects = objects(&only.operation.objects).map(Fact::named);
        let dangers = dangers(&only.operation.traits).map(|danger| Fact {
            label: "Take care",
            words: danger.to_owned(),
            value: div().child(danger),
        });
        [reach].into_iter().chain(objects).chain(dangers).collect()
    }

    fn reach_label(&self) -> &'static str {
        match self.returns() {
            Returns::Rows => "Rows matched",
            Returns::Documents => "Matched",
        }
    }

    fn reach(&self, (asked, tokens): (&AskedOperation, &Tokens)) -> Stateful<Div> {
        let reach = reach_of(&asked.preview, self.returns());
        let words = format!("{}: {}", self.reach_label(), reach.in_words());
        read_as(("reach", words), reach_view(reach, tokens))
    }

    /// What is known about a script as a whole.
    fn script(&self, tokens: &Tokens) -> Div {
        let guess = "This script may do more or less than this. What it changes is only known when \
                     it runs.";
        let warning = |words: Text| div().text_color(tokens.amber).child(words);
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
            .child(warning(text!(guess)))
            .children(reach)
            .children(dangers.enumerate().map(|(index, danger)| {
                warning(text!(id = ("danger", index), danger))
                    .debug_selector(|| "danger of the script".to_owned())
            }))
    }

    fn operation(&self, place: usize, tokens: &Tokens) -> Option<Div> {
        let asked = self.question.operations.get(place)?;
        let text = self.texts.get(place)?;
        let reach = match asked.extent {
            Extent::Whole => Some(self.reach((asked, tokens))),
            Extent::Cut | Extent::Named => None,
        };
        let warning = |words: Text| div().text_color(tokens.amber).child(words);
        let missing = text.missing.map(|missing| warning(text!(missing)));
        let dangers = text.dangers.iter().copied().enumerate();
        let dangers = dangers.map(|(index, it)| warning(text!(id = ("danger", index), it)));
        let source = text.source.clone().map(|source| {
            let shown = code_text(div().child(source.clone())).text_color(tokens.muted);
            read_as(("source", format!("Its source: {source}")), shown)
        });
        let risk = risk_word(asked.operation.risk);
        let words = format!("{risk}: {}", text.summary);
        Some(
            div()
                .debug_selector(|| format!("operation {place}"))
                .pl(px(12.))
                .border_l_2()
                .border_color(tokens.strong_line)
                .child(read_as(
                    ("summary", words),
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_x(px(10.))
                        .child(code_text(div().child(text.summary.clone())).min_w_0())
                        .child(div().text_color(tokens.dim).child(risk)),
                ))
                .children(source)
                .children(missing)
                .children(reach)
                .children(dangers),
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
                .child(text!("The rows it reaches are too large to show here.")),
            Sample::Shown => {
                let kind = kind_of((&asked.operation.summary, &counted.preview))?;
                preview_table((kind, &counted.preview), cx)
            }
        };
        let name = (self.question.operations.len() > 1).then(|| self.texts.get(place));
        let name = name.flatten().map(|text| {
            let name = text.summary.clone();
            let shown = code_text(div().child(name.clone())).text_color(muted);
            read_as(("name", format!("About: {name}")), shown)
        });
        Some(
            div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .children(name)
                .child(rows),
        )
    }

    pub(super) fn part(&self, index: usize, cx: &Context<Self>) -> AnyElement {
        let tokens = cx.tokens();
        // The list does not count margins of its own when it tells where a part is.
        let row = |above: f32| {
            let row = div().id(("part", index));
            let row = match index {
                0 => row.pt(px(above) + MARGIN),
                _ => row.pt(px(above)),
            };
            match index + 1 == self.parts.len() {
                true => row.pb(MARGIN),
                false => row,
            }
        };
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
                .child(text!(title.clone())),
            Some(Part::Operation(place)) => row(8.).children(self.operation(*place, tokens)),
            Some(Part::Preview(place)) => row(16.).children(self.preview(*place, cx)),
            Some(Part::Link) => row(16.).flex().child(self.open_in_main_window(cx)),
        };
        row.into_any_element()
    }

    fn open(&self, (window, cx): (&mut Window, &mut Context<Self>)) {
        super::show_in_main_window(self.id(), cx);
        window.remove_window();
    }

    fn open_in_main_window(&self, cx: &Context<Self>) -> Stateful<Div> {
        let words = format!("Open in {APP_NAME}");
        div()
            .id("open in the main window")
            .role(Role::Link)
            .aria_label(words.clone())
            .flex_none()
            .cursor_pointer()
            .text_color(cx.tokens().accent)
            .child(words)
            .on_click(cx.listener(|request, _, window, cx| request.open((window, cx))))
            // Otherwise GPUI clicks where the link would be, and out of view that is a button.
            .on_a11y_action(Action::Click, {
                let request = cx.weak_entity();
                move |_, window, cx| {
                    // An error means that the request is gone.
                    request
                        .update(cx, |request, cx| request.open((window, cx)))
                        .unwrap_or(());
                }
            })
    }
}

/// Something about the only operation. A screen reader gets it in one go.
struct Fact {
    label: &'static str,
    /// The same as the value.
    words: String,
    value: Div,
}

impl Fact {
    fn named((label, name): (&'static str, String)) -> Self {
        Self {
            label,
            words: name.clone(),
            value: code_text(name),
        }
    }
}

fn reach_view(reach: Reach, tokens: &Tokens) -> Div {
    match reach {
        Reach::Known(words) => div().child(words),
        Reach::NotKnown(words) => div().text_color(tokens.muted).child(words),
        Reach::Failed(words) => div().min_w_0().text_color(tokens.amber).child(words),
        Reach::Old(words) => div()
            .child(div().text_color(tokens.amber).child(OUT_OF_DATE))
            .child(div().text_color(tokens.dim).child(words)),
    }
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
        let in_view = self.parts_in_view();
        let above = self.out_of_view((Side::Above, &in_view), (window, cx));
        let below = self.out_of_view((Side::Below, &in_view), (window, cx));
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
            .children(above)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .child(list(self.list.clone(), part).size_full().px(px(24.))),
            )
            .child(self.look_at_view(in_view, cx))
            .children(below)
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
