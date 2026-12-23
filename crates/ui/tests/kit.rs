use std::{cell::RefCell, rc::Rc};

use datawicket_access::Effect;
use datawicket_ui::{
    ActiveTokens, Assets, Availability, Button, EffectControl, IconName, Logo, PickerChip,
    SegmentedControl, Tab, Tokens, shortcut_text, window_surface,
};
use gpui::{
    AppContext, AssetSource, Context, IntoElement, KeyUpEvent, Keystroke, ParentElement, Render,
    TestAppContext, VisualTestContext, Window,
};
use gpui_component::{ActiveTheme, Root, Theme, ThemeMode};

type Used = Rc<RefCell<Vec<&'static str>>>;

struct EveryControl {
    used: Used,
}

impl Render for EveryControl {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let use_control = |name| {
            let used = self.used.clone();
            move || used.borrow_mut().push(name)
        };
        let button = use_control("button");
        let unavailable = use_control("unavailable");
        let segment = use_control("segment");
        let effect = use_control("effect");
        let chip = use_control("chip");
        let tab = use_control("tab");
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
            .child(EffectControl::new("read", Effect::Ask).on_select(move |_, _, _| effect()))
            .child(PickerChip::new("Schema", "public").on_click(move |_, _, _| chip()))
            .child(Tab::new("tab", "orders", Logo::PostgreSql).on_click(move |_, _, _| tab()))
    }
}

#[gpui::test]
fn every_control_works_from_the_keyboard(cx: &mut TestAppContext) {
    cx.update(|cx| datawicket_ui::init(cx).unwrap());
    let used = Used::default();
    let window = cx.add_window(|window, cx| {
        let controls = cx.new(|_| EveryControl { used: used.clone() });
        Root::new(controls, window, cx)
    });
    let cx = &mut VisualTestContext::from_window(window.into(), cx);
    for _ in 0..7 {
        cx.simulate_keystrokes("tab enter");
        cx.simulate_event(KeyUpEvent {
            keystroke: Keystroke::parse("enter").unwrap(),
        });
    }
    assert_eq!(
        *used.borrow(),
        [
            "button", "segment", "effect", "effect", "effect", "chip", "tab"
        ]
    );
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
    assert_eq!(files.len(), IconName::ALL.len() + 2);
    for file in files {
        assert!(Assets.load(&file).unwrap().is_some());
    }
    assert!(Assets.load("icons/nothing.svg").unwrap().is_none());
}

#[test]
fn an_engine_names_its_logo() {
    assert_eq!(Logo::try_from("postgresql"), Ok(Logo::PostgreSql));
    assert_eq!(Logo::try_from("mongodb"), Ok(Logo::MongoDb));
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
