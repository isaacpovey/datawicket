use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::Duration,
};

use datawicket_access::Effect;
use datawicket_core::connection::Environment;
use datawicket_ui::{
    ActiveTokens, Assets, Availability, Button, ConnectionFace, ConnectionLabel, EffectControl,
    IconName, Logo, PickerChip, Pill, SegmentedControl, Tab, Tokens, shortcut_text, window_surface,
};
use gpui::{
    AppContext, AssetSource, Context, IntoElement, KeyUpEvent, Keystroke, Modifiers, ParentElement,
    Render, TestAppContext, VisualTestContext, Window, point, px,
};
use gpui_component::{ActiveTheme, Root, Theme, ThemeMode, tooltip::Tooltip};

type Uses = Rc<RefCell<Vec<Use>>>;

#[derive(Debug, Clone, Copy, PartialEq)]
enum Use {
    Button,
    UnavailableButton,
    Segment,
    Choice(Effect),
    Chip,
    Pill,
    Tab,
}

struct EveryControl {
    uses: Uses,
}

impl Render for EveryControl {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let record = |used| {
            let uses = self.uses.clone();
            move || uses.borrow_mut().push(used)
        };
        let button = record(Use::Button);
        let unavailable = record(Use::UnavailableButton);
        let segment = record(Use::Segment);
        let choices = self.uses.clone();
        let chip = record(Use::Chip);
        let pill = record(Use::Pill);
        let tab = record(Use::Tab);
        window_surface(cx)
            .child(Button::new("Run").on_click(move |_, _, _| button()))
            .child(
                Button::new("Save")
                    .availability(Availability::Unavailable)
                    .on_click(move |_, _, _| unavailable()),
            )
            .child(
                SegmentedControl::new("format", "table")
                    .segment("table", "Table")
                    .on_select(move |_, _, _| segment()),
            )
            .child(
                EffectControl::new("read", Effect::Ask).on_select(move |effect, _, _| {
                    choices.borrow_mut().push(Use::Choice(*effect));
                }),
            )
            .child(PickerChip::new("Schema", "public").on_click(move |_, _, _| chip()))
            .child(
                Pill::new("Read only").on_click("Allow writes in this tab", move |_, _, _| pill()),
            )
            .child(Tab::new("tab", "orders", Logo::PostgreSql).on_click(move |_, _, _| tab()))
    }
}

#[gpui::test]
fn every_control_works_from_the_keyboard(cx: &mut TestAppContext) {
    cx.update(|cx| datawicket_ui::init(cx).unwrap());
    let uses = Uses::default();
    let window = cx.add_window(|window, cx| {
        let controls = cx.new(|_| EveryControl { uses: uses.clone() });
        Root::new(controls, window, cx)
    });
    let cx = &mut VisualTestContext::from_window(window.into(), cx);
    for _ in 0..8 {
        cx.simulate_keystrokes("tab enter");
        cx.simulate_event(KeyUpEvent {
            keystroke: Keystroke::parse("enter").unwrap(),
        });
    }
    assert_eq!(
        *uses.borrow(),
        [
            Use::Button,
            Use::Segment,
            Use::Choice(Effect::Allow),
            Use::Choice(Effect::Ask),
            Use::Choice(Effect::Deny),
            Use::Chip,
            Use::Pill,
            Use::Tab,
        ]
    );
}

struct InAList;

impl Render for InAList {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let control = EffectControl::new("read", Effect::Ask).in_a_list(Some(Effect::Deny));
        window_surface(cx).child(control)
    }
}

#[gpui::test]
fn tab_passes_over_a_control_that_a_list_moves_in(cx: &mut TestAppContext) {
    cx.update(|cx| datawicket_ui::init(cx).unwrap());
    let (_, cx) = cx.add_window_view(|_, _| InAList);
    cx.simulate_keystrokes("tab");
    assert!(cx.update(|window, cx| window.focused(cx)).is_none());
}

struct TwoConnections;

impl Render for TwoConnections {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let label = |id| {
            let connection = ConnectionFace {
                logo: Logo::PostgreSql,
                name: "shop".into(),
                environment: Environment::Production,
            };
            ConnectionLabel::new(id, connection)
        };
        window_surface(cx)
            .child(label("first"))
            .child(label("second"))
    }
}

#[gpui::test]
fn each_connection_name_shows_in_full_on_hover(cx: &mut TestAppContext) {
    let shown = Rc::new(Cell::new(0));
    cx.update(|cx| {
        datawicket_ui::init(cx).unwrap();
        let shown = shown.clone();
        cx.observe_new::<Tooltip>(move |_, _, _| shown.set(shown.get() + 1))
            .detach();
    });
    let (_, cx) = cx.add_window_view(|_, _| TwoConnections);
    for (row, expected) in [(10., 1), (30., 2)] {
        cx.simulate_mouse_move(point(px(40.), px(row)), None, Modifiers::none());
        cx.executor().advance_clock(Duration::from_secs(1));
        cx.run_until_parked();
        assert_eq!(shown.get(), expected);
    }
}

#[gpui::test]
fn gpui_component_widgets_use_our_colours(cx: &mut TestAppContext) {
    cx.update(|cx| {
        datawicket_ui::init(cx).unwrap();
        for (mode, tokens) in [
            (ThemeMode::Dark, Tokens::dark()),
            (ThemeMode::Light, Tokens::light()),
        ] {
            Theme::change(mode, None, cx);
            assert_eq!(*cx.tokens(), tokens);
            assert_eq!(cx.theme().background, tokens.background);
            assert_eq!(cx.theme().foreground, tokens.text);
            assert_eq!(cx.theme().border, tokens.line);
            assert_eq!(cx.theme().ring, tokens.accent);
        }
    });
}

#[test]
fn every_icon_and_logo_is_bundled() {
    let files = Assets.list("").unwrap();
    assert_eq!(files.len(), IconName::ALL.len() + 7);
    for file in files {
        assert!(Assets.load(&file).unwrap().is_some());
    }
    assert!(Assets.load("icons/nothing.svg").unwrap().is_none());
}

#[test]
fn an_engine_names_its_logo() {
    assert_eq!(Logo::try_from("postgres"), Ok(Logo::PostgreSql));
    assert_eq!(Logo::try_from("mongo"), Ok(Logo::MongoDb));
    assert_eq!(Logo::try_from("sqlserver"), Ok(Logo::SqlServer));
    assert!(Logo::try_from("oracle").is_err());
}

#[test]
fn writes_shortcuts_the_way_macos_does() {
    let cases = [
        ("cmd-k", "⌘K"),
        ("shift-cmd-enter", "⇧⌘↵"),
        ("alt-cmd-b", "⌥⌘B"),
        ("ctrl-alt-shift-cmd-p", "⌃⌥⇧⌘P"),
        ("cmd-,", "⌘,"),
        ("space", "Space"),
        ("escape", "esc"),
    ];
    for (keys, expected) in cases {
        assert_eq!(shortcut_text(&Keystroke::parse(keys).unwrap()), expected);
    }
}
