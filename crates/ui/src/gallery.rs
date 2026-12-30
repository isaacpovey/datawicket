use datawicket_access::Effect;
use datawicket_core::connection::Environment;
use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, ParentElement, Render,
    StatefulInteractiveElement, Styled, Window, div, px,
};
use gpui_component::{ActiveTheme, Theme, ThemeMode};

use crate::{
    ActiveTokens, Availability, Button, ButtonKind, ConnectionFace, ConnectionLabel, EffectControl,
    EmptyState, ErrorState, Icon, IconName, KeyValueList, Logo, PickerChip, Pill, Progress,
    SegmentedControl, Selection, Severity, StatusRow, Tab, Tone, code_text, title, window_surface,
};

const LONG_NAME: &str = "shop-orders-read-replica-for-reporting-and-exports";

/// Every component in every state, to compare with the mock-ups.
pub struct Gallery;

impl Render for Gallery {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tokens = cx.tokens();
        window_surface(cx)
            .id("gallery")
            .overflow_y_scroll()
            .px(px(24.))
            .pt(px(16.))
            .pb(px(24.))
            .flex()
            .flex_col()
            .gap(px(16.))
            .child(
                div()
                    .flex()
                    .justify_between()
                    .child(title("Components"))
                    .child(theme_switch(cx.theme().mode)),
            )
            .children(sections().into_iter().map(|(name, examples)| {
                div()
                    .flex()
                    .flex_none()
                    .gap(px(16.))
                    .child(
                        div()
                            .w(px(112.))
                            .flex_none()
                            .py(px(4.))
                            .text_color(tokens.dim)
                            .child(name),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(px(12.))
                            .children(examples),
                    )
            }))
    }
}

fn theme_switch(mode: ThemeMode) -> SegmentedControl<ThemeMode> {
    SegmentedControl::new("theme", mode)
        .segment(ThemeMode::Dark, "Dark")
        .segment(ThemeMode::Light, "Light")
        .on_select(|mode, window, cx| Theme::change(*mode, Some(window), cx))
}

fn sections() -> Vec<(&'static str, Vec<AnyElement>)> {
    vec![
        ("Button", buttons()),
        ("Unavailable", unavailable_buttons()),
        ("Segmented", segmented_controls()),
        ("Allow, ask, deny", effect_controls()),
        ("Picker chip", picker_chips()),
        ("Pill", pills()),
        ("Connection", connection_labels()),
        ("Tab", tabs()),
        ("Status row", status_rows()),
        ("Key and value", vec![key_values()]),
        ("Empty", empty_states()),
        ("Error", error_states()),
        ("Icon", icons()),
    ]
}

fn buttons() -> Vec<AnyElement> {
    [
        Button::new("Run")
            .kind(ButtonKind::Primary)
            .icon(IconName::Play)
            .shortcut("⌘↵"),
        Button::new("Save query").shortcut("⌘S"),
        Button::new("Explain").kind(ButtonKind::Quiet),
        Button::new("Reject").kind(ButtonKind::Danger),
        Button::new("Format").icon(IconName::Braces),
        Button::icon_only(IconName::DetailsPanel, "Show details").shortcut("⌥⌘B"),
    ]
    .map(IntoElement::into_any_element)
    .into()
}

fn unavailable_buttons() -> Vec<AnyElement> {
    [
        ("Run on production", ButtonKind::Primary),
        ("Save 2 changes", ButtonKind::Plain),
        ("Discard", ButtonKind::Quiet),
        ("Delete", ButtonKind::Danger),
    ]
    .map(|(label, kind)| {
        Button::new(label)
            .kind(kind)
            .availability(Availability::Unavailable)
            .into_any_element()
    })
    .into()
}

fn segmented_controls() -> Vec<AnyElement> {
    ["Table", "JSON", "Chart"]
        .map(|selected| {
            SegmentedControl::new(selected, selected)
                .segment("Table", "Table")
                .segment("JSON", "JSON")
                .segment("Chart", "Chart")
                .into_any_element()
        })
        .into()
}

fn effect_controls() -> Vec<AnyElement> {
    [
        ("allow", Effect::Allow),
        ("ask", Effect::Ask),
        ("deny", Effect::Deny),
    ]
    .map(|(id, effect)| EffectControl::new(id, effect).into_any_element())
    .into()
}

fn shop(id: &'static str) -> ConnectionLabel {
    ConnectionLabel::new(
        id,
        ConnectionFace {
            logo: Logo::PostgreSql,
            name: "shop".into(),
            environment: Environment::Production,
        },
    )
}

fn picker_chips() -> Vec<AnyElement> {
    vec![
        PickerChip::new("Connection", shop("in a chip").gap(px(5.))).into_any_element(),
        PickerChip::new("Schema", "public").into_any_element(),
        div()
            .w(px(180.))
            .flex()
            .child(PickerChip::new(
                "Long connection",
                ConnectionLabel::new(
                    "long",
                    ConnectionFace {
                        logo: Logo::PostgreSql,
                        name: LONG_NAME.into(),
                        environment: Environment::Staging,
                    },
                )
                .gap(px(5.)),
            ))
            .into_any_element(),
    ]
}

fn pills() -> Vec<AnyElement> {
    [
        Pill::new("orders").icon(IconName::Table),
        Pill::new("Links open").tone(Tone::Accent),
        Pill::new("Changes production").tone(Tone::Danger),
        Pill::new("Read only")
            .icon(IconName::Lock)
            .tone(Tone::Warning),
        Pill::new("Allowed")
            .icon(IconName::Check)
            .tone(Tone::Success),
    ]
    .map(IntoElement::into_any_element)
    .into()
}

fn connection_labels() -> Vec<AnyElement> {
    [
        (Logo::PostgreSql, "shop", Environment::Production),
        (Logo::MongoDb, "activity", Environment::Staging),
        (Logo::PostgreSql, "shop-local", Environment::Development),
        (Logo::MongoDb, LONG_NAME, Environment::Production),
    ]
    .map(|(logo, name, environment)| {
        let connection = ConnectionFace {
            logo,
            name: name.into(),
            environment,
        };
        div()
            .max_w(px(200.))
            .child(ConnectionLabel::new(name, connection))
            .into_any_element()
    })
    .into()
}

fn tabs() -> Vec<AnyElement> {
    [
        Tab::new("selected", "Late orders", Logo::PostgreSql)
            .environment(Environment::Production)
            .selection(Selection::Selected),
        Tab::new("unselected", "events", Logo::MongoDb).environment(Environment::Staging),
        Tab::new("app", "Agents", IconName::Agent),
        Tab::new("long", LONG_NAME, Logo::PostgreSql).environment(Environment::Production),
    ]
    .map(IntoElement::into_any_element)
    .into()
}

fn status_rows() -> Vec<AnyElement> {
    let rows = [
        StatusRow::new("Signed in to AWS", Progress::Done).detail("expires in 42 min"),
        StatusRow::new("Reached the server", Progress::Failed).detail("timed out"),
        StatusRow::new("Logged in as reporting", Progress::Waiting),
    ];
    vec![div().w(px(420.)).children(rows).into_any_element()]
}

fn key_values() -> AnyElement {
    div()
        .w(px(320.))
        .child(
            KeyValueList::default()
                .row("Rows", "184,201")
                .row("Primary key", code_text("id"))
                .row("Connection", shop("in a list")),
        )
        .into_any_element()
}

fn empty_states() -> Vec<AnyElement> {
    [
        EmptyState::new(
            "No connections yet",
            "Add a database to look at its tables and run queries.",
        )
        .action(Button::new("New connection").kind(ButtonKind::Primary)),
        EmptyState::new("Nothing selected", "Select a row to see its details here."),
    ]
    .map(|state| div().flex_1().h(px(120.)).child(state).into_any_element())
    .into()
}

fn error_states() -> Vec<AnyElement> {
    [
        ErrorState::new(
            "Your AWS session has expired",
            "Sign in again to test this connection.",
        )
        .icon(IconName::Key)
        .severity(Severity::NeedsAttention)
        .action(Button::new("Sign in to AWS").kind(ButtonKind::Primary)),
        ErrorState::new("The query stopped", "There is no column called totl."),
        ErrorState::new(
            "The connection to shop was lost",
            "The server closed it. Your query is still here.",
        )
        .action(Button::new("Reconnect")),
    ]
    .map(|state| {
        div()
            .flex_1()
            .min_w(px(360.))
            .child(state)
            .into_any_element()
    })
    .into()
}

fn icons() -> Vec<AnyElement> {
    IconName::ALL
        .iter()
        .map(|name| Icon::from(*name).into_any_element())
        .chain(
            [
                Logo::PostgreSql,
                Logo::MongoDb,
                Logo::SqlServer,
                Logo::ClaudeCode,
                Logo::Codex,
                Logo::Cursor,
                Logo::T3Code,
            ]
            .map(|logo| Icon::from(logo).into_any_element()),
        )
        .collect()
}
