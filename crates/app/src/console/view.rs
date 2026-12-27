use std::time::Duration;

use datawicket_core::{connection::Environment, engine::Returns};
use datawicket_runtime::{ConnectionState, Step};
use datawicket_ui::{
    ActiveTokens, Availability, Button, ButtonKind, ConnectionLabel, Icon, IconName, PickerChip,
    Pill, Tokens, Tone, code_text,
};
use gpui::{
    AnyElement, App, Context, Div, Entity, FontFeatures, InteractiveElement, IntoElement,
    ParentElement, Pixels, Render, SharedString, Styled, WeakEntity, Window, div,
    prelude::FluentBuilder, px,
};
use gpui_component::{
    input::{Editor, GutterStyle},
    menu::{DropdownMenu, PopupMenu, PopupMenuItem},
    resizable::{resizable_panel, v_resizable},
};

use super::{
    Console,
    access::Access,
    results::Ending,
    run::{FOR_DOCUMENTS, ROW_LIMIT, Scope},
    words::{count, time_ago, time_taken, title_of},
    work::Work,
};
use crate::{
    actions::{CancelRun, RunAll, RunStatement, Save, with_shortcut},
    complete::with_completion,
    services::KnownConnection,
    shell::{Content, View},
};

/// In bytes. Reading more on every close would hold up the window, and asking costs little.
const LONGEST_BLANK: usize = 10_000;
const LONGEST_NAME: Pixels = px(380.);

impl View for Entity<Console> {
    fn title(&self, cx: &App) -> SharedString {
        let console = self.read(cx);
        match console.saved_query(cx) {
            Some(query) => query.name.clone().into(),
            None => title_of(console.text(cx)),
        }
    }

    fn logo(&self, cx: &App) -> Icon {
        self.read(cx)
            .connection(cx)
            .map_or_else(|| IconName::Terminal.into(), |it| it.face.logo.into())
    }

    fn environment(&self, cx: &App) -> Option<Environment> {
        Some(self.read(cx).connection(cx)?.environment)
    }

    fn content(&self, cx: &App) -> Content {
        let console = self.read(cx);
        Content {
            connection: console.connection(cx).map(|connection| connection.id),
            database: console.link.as_ref().and_then(|it| it.database.clone()),
            schema: console.schema(cx),
            text: console.text(cx).clone(),
            saved_query: console.being_added.or(console.saved_query),
        }
    }

    fn focus(&self, window: &mut Window, cx: &mut App) {
        let editor = self.read(cx).editor.clone();
        editor.update(cx, |editor, cx| editor.focus(window, cx));
    }

    fn lost_on_close(&self, cx: &App) -> Option<SharedString> {
        let console = self.read(cx);
        match console.saved_query(cx) {
            Some(query) if console.text(cx).slice(..) == query.source.as_str() => None,
            Some(_) => Some("Unsaved changes will be lost.".into()),
            None => (!console.is_blank(cx)).then(|| "The unsaved query will be lost.".into()),
        }
    }

    fn render(&self, _: &mut Window, _: &mut App) -> AnyElement {
        self.clone().into_any_element()
    }

    fn footer(&self, _: &mut Window, cx: &mut App) -> Option<AnyElement> {
        let console = self.read(cx);
        let has_rows = console
            .grid()
            .is_some_and(|grid| grid.read(cx).row_count(cx) > 0);
        let (limits, opens) = match console.returns(cx) {
            Returns::Rows => (
                format!("Limit {}", count(ROW_LIMIT.get(), "row")),
                has_rows.then_some("Space open row"),
            ),
            Returns::Documents => (
                format!(
                    "Stops after {}s or {}",
                    FOR_DOCUMENTS.time.as_secs(),
                    count(FOR_DOCUMENTS.rows.get(), "document")
                ),
                console.documents().map(|_| "Space open document"),
            ),
        };
        let status = div().flex_1().min_w_0().truncate();
        Some(
            div()
                .w_full()
                .flex()
                .items_center()
                .gap(px(14.))
                .child(status.child(console.status(cx)))
                .child(limits)
                .children(opens)
                .into_any_element(),
        )
    }

    fn details(&self, window: &mut Window, cx: &mut App) -> Option<AnyElement> {
        let console = self.read(cx);
        let script = console.shown.as_ref()?.script.as_ref();
        match script {
            Some(script) => script.details(console.documents(), (window, cx)),
            None => console.grid()?.read(cx).details(cx),
        }
    }
}

impl Console {
    fn with_actions(&self, element: Div, cx: &mut Context<Self>) -> Div {
        element
            .on_action(cx.listener(|console, _: &RunStatement, window, cx| {
                console.run(Scope::Statement, (window, cx));
            }))
            .on_action(cx.listener(|console, _: &RunAll, window, cx| {
                console.run(Scope::Everything, (window, cx));
            }))
            .when(!self.is_blank(cx), |console| {
                console.on_action(
                    cx.listener(|console, _: &Save, window, cx| console.save(window, cx)),
                )
            })
            .when(self.work.is_some(), |console| {
                console.on_action(cx.listener(|console, _: &CancelRun, _, cx| console.cancel(cx)))
            })
    }

    fn is_blank(&self, cx: &App) -> bool {
        let text = self.text(cx);
        text.len() <= LONGEST_BLANK && text.chars().all(char::is_whitespace)
    }

    /// What the strip under the results says.
    fn status(&self, cx: &App) -> AnyElement {
        if let Some(exported) = &self.exported {
            return exported.clone().into_any_element();
        }
        let Some(link) = &self.link else {
            return "No connection".into_any_element();
        };
        let words = match &*link.state.borrow() {
            ConnectionState::Closed => "Not connected".to_owned(),
            ConnectionState::Opening(step) => opening_words(*step).to_owned(),
            ConnectionState::NeedsAwsSignIn { profile } => {
                format!("The AWS session for {profile} has expired")
            }
            ConnectionState::Failed(_) => "Not connected. The next run connects again.".to_owned(),
            ConnectionState::Open => return self.last_run(cx),
        };
        words.into_any_element()
    }

    fn last_run(&self, cx: &App) -> AnyElement {
        let finished = self.shown.as_ref().and_then(|shown| shown.finished);
        let user = self
            .link
            .as_ref()
            .and_then(|link| link.runner.user.borrow().clone());
        let words = match finished {
            Some(at) => {
                let took = self
                    .script_took()
                    .map(|took| format!(" in {}", time_taken(took)));
                format!("Ran {}{}", time_ago(at.elapsed()), took.unwrap_or_default())
            }
            None => "Connected".to_owned(),
        };
        let user = user.into_iter().flat_map(|user| {
            let name = code_text(user).text_size(px(12.));
            let name = name.text_color(cx.tokens().text);
            ["as".into_any_element(), name.into_any_element()]
        });
        let problem = self
            .link
            .as_ref()
            .and_then(|link| link.names.read(cx).problem.as_ref())
            .map(|problem| format!("· {problem}"));
        div()
            .flex()
            .gap(px(4.))
            .child(words)
            .children(user)
            .children(problem)
            .into_any_element()
    }

    /// Statements say it beside their rows.
    fn script_took(&self) -> Option<Duration> {
        let shown = self.shown.as_ref()?;
        shown.script.as_ref()?;
        match shown.results.ending.as_ref()? {
            Ending::Finished(summary) => Some(summary.took),
            Ending::Cancelled | Ending::Failed(_) => None,
        }
    }

    fn toolbar(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        div()
            .h(px(44.))
            .flex_none()
            .flex()
            .items_center()
            .gap(px(8.))
            .px(px(16.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(self.connection_picker(cx))
                    .children(self.database_picker(cx))
                    .children(self.schema_picker(cx))
                    .children(self.read_route(cx))
                    .children(self.access_pill(cx)),
            )
            .child(self.run_button(window, cx))
    }

    fn connection_picker(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let known = &self.services.known;
        let label = match self.connection(cx) {
            Some(connection) => ConnectionLabel::new("chosen", connection.face.clone())
                .gap(px(5.))
                .into_any_element(),
            None if known.read(cx).all().is_empty() => "No connections yet".into_any_element(),
            None => "Choose a connection".into_any_element(),
        };
        let console = cx.weak_entity();
        let known = known.clone();
        PickerChip::new("Connection", label).dropdown_menu(move |menu, _, cx| {
            let connections = known.read(cx).all().iter();
            let items = connections.map(|connection| connection_item(connection, console.clone()));
            items.fold(menu, PopupMenu::item)
        })
    }

    fn read_route(&self, cx: &mut Context<Self>) -> Option<Pill> {
        let link = self.link.as_ref()?;
        let toggle = self.can_switch_reads().then(|| {
            cx.listener(|console, _, _, cx| {
                console.toggle_reads(cx);
            })
        });
        link.runner
            .reads
            .pill(&link.connection.writer.target, toggle)
    }

    fn can_switch_reads(&self) -> bool {
        self.work.is_none() && !self.writes.are_running()
    }

    pub(super) fn toggle_reads(&mut self, cx: &mut Context<Self>) {
        if !self.can_switch_reads() {
            return;
        }
        let Some(link) = &mut self.link else {
            return;
        };
        link.runner.reads = link.runner.reads.toggled();
        link.places.clear();
        self.shown = None;
        self.unstarted = None;
        self.exported = None;
        cx.notify();
    }

    fn access_pill(&self, cx: &mut Context<Self>) -> Option<Pill> {
        let toggle = cx.listener(|console, _, _, cx| console.toggle_access(cx));
        if self.is_stopping_writes() {
            return Some(Pill::new("Stopping writes").tone(Tone::Warning));
        }
        if self.link.as_ref()?.connection.writer.read_only {
            return Some(Pill::new("Read only").icon(IconName::Lock));
        }
        Some(match self.access()? {
            Access::ReadOnly => Pill::new("Read only")
                .icon(IconName::Lock)
                .on_click("Allow writes in this tab", toggle),
            Access::Writable => Pill::new("Writes allowed")
                .tone(Tone::Warning)
                .on_click("Make this tab read only", toggle),
        })
    }

    fn run_button(&self, window: &Window, cx: &mut Context<Self>) -> Button {
        if let Some((work, _)) = self.visible_work() {
            let cancel = Button::new(if work.is_cancelling() {
                "Cancelling"
            } else {
                "Cancel"
            });
            return with_shortcut(cancel, &CancelRun, window)
                .on_click(cx.listener(|console, _, _, cx| console.cancel(cx)));
        }
        let connection = self.connection(cx);
        let label = match connection.map(|connection| connection.environment) {
            Some(Environment::Production) => "Run on production",
            Some(Environment::Staging | Environment::Development) | None => "Run",
        };
        let availability = match connection {
            Some(_) => Availability::Available,
            None => Availability::Unavailable,
        };
        let run = Button::new(label)
            .icon(IconName::Play)
            .kind(ButtonKind::Primary)
            .availability(availability);
        with_shortcut(run, &RunStatement, window).on_click(
            cx.listener(|console, _, window, cx| console.run(Scope::Statement, (window, cx))),
        )
    }

    pub(super) fn visible_work(&self) -> Option<(&Work, Duration)> {
        let work = self.work.as_ref()?;
        Some((work, work.time_to_show()?))
    }
}

fn connection_item(connection: &KnownConnection, console: WeakEntity<Console>) -> PopupMenuItem {
    let (id, face) = (connection.id, connection.face.clone());
    PopupMenuItem::element(move |_, _| {
        let label = ConnectionLabel::new(SharedString::from(id.0.to_string()), face.clone());
        div().w_full().max_w(LONGEST_NAME).child(label)
    })
    .on_click(move |_, _, cx| {
        // The tab was closed.
        console
            .update(cx, |console, cx| console.switch_to(id, cx))
            .unwrap_or(());
    })
}

fn opening_words(step: Step) -> &'static str {
    match step {
        Step::AwsSession => "Checking the AWS session…",
        Step::Tunnel => "Opening the tunnel…",
        Step::Certificate | Step::SignIn => "Signing in…",
    }
}

/// Beside the text of an editor.
pub fn line_numbers(tokens: &Tokens) -> GutterStyle {
    GutterStyle::default()
        .with_gap(px(18.))
        .with_line_number_color(tokens.dim)
}

impl Render for Console {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tokens = cx.tokens();
        let editor = Editor::new(&self.editor)
            .h(gpui::relative(1.))
            .appearance(false)
            .bordered(false)
            .line_height(px(22.))
            .gutter_style(line_numbers(tokens))
            .aria_label("Query");
        let panes = v_resizable("console")
            .with_state(&self.split)
            .child(
                resizable_panel()
                    .size(px(254.))
                    .size_range(px(80.)..px(4_000.))
                    .child(with_completion(
                        div()
                            .size_full()
                            .font_features(FontFeatures::disable_ligatures())
                            .child(editor),
                        (&self.completion, cx),
                    )),
            )
            .child(
                resizable_panel().size_range(px(120.)..px(4_000.)).child(
                    div()
                        .size_full()
                        .border_t_1()
                        .border_color(tokens.line)
                        .child(self.result_pane(cx)),
                ),
            );
        self.with_actions(div().key_context("Console"), cx)
            .size_full()
            .flex()
            .flex_col()
            .child(self.toolbar(window, cx))
            .child(div().flex_1().min_h_0().child(panes))
    }
}
