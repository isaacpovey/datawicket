use datawicket_store::Settings;
use datawicket_ui::{Appearance, window_root};
use gpui::{Hsla, WindowOptions};

use super::{
    connections::{Opened, open},
    *,
};
use crate::settings::load_appearance;

#[gpui::test]
fn a_page_is_there_once_and_not_after_a_restart(cx: &mut TestAppContext) {
    let it = open("activity", cx);
    it.cx.simulate_keystrokes("cmd-, cmd-t");
    // Of the tabs that come back.
    assert_eq!(it.layout.borrow().active_tab, 0);
    it.cx.simulate_keystrokes("cmd-,");
    let purposes = it.shell.read_with(it.cx, |shell, _| {
        let tabs = shell.tabs.iter().map(|tab| tab.purpose.clone());
        (tabs.collect::<Vec<_>>(), shell.tabs.active_position())
    });
    let expected = vec![
        Purpose::Page(Page::Settings),
        Purpose::Work(TabKind::Console),
    ];
    assert_eq!(purposes, (expected, 0));
    assert_eq!(it.layout.borrow().tabs.len(), 1);
}

/// Remembers the background it was last drawn on.
struct Background(Rc<Cell<Hsla>>);

impl Render for Background {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.0.set(cx.tokens().background);
        div()
    }
}

#[gpui::test]
fn a_theme_changes_every_window_at_once_and_is_kept(cx: &mut TestAppContext) {
    let mut it = open("activity", cx);
    let other_windows = [(); 2].map(|()| {
        let drawn = Rc::new(Cell::default());
        let view = Background(Rc::clone(&drawn));
        it.cx.update(|_, cx| {
            cx.open_window(WindowOptions::default(), |window, cx| {
                let view = cx.new(|_| view);
                window_root(view, window, cx)
            })
            .detach();
        });
        drawn
    });
    it.cx.update(|window, _| window.activate_window());
    let settings = Settings::new(it.store.clone());
    // The system is light in tests.
    for (keys, chosen, is_dark) in [
        ("cmd-, tab tab tab", Appearance::Dark, true),
        ("shift-tab", Appearance::Light, false),
        ("tab", Appearance::Dark, true),
        ("shift-tab shift-tab", Appearance::System, false),
    ] {
        it.cx.simulate_keystrokes(keys);
        press_and_release(it.cx, "enter");
        for drawn in &other_windows {
            assert_eq!(drawn.get().l < 0.5, is_dark, "{chosen:?}");
        }
        let kept = |it: &mut Opened| it.runtime.block_on(load_appearance(&settings)).unwrap();
        it.wait_for(kept, &chosen);
    }
}

#[gpui::test]
fn the_theme_that_was_chosen_last_is_kept(cx: &mut TestAppContext) {
    let mut it = open("activity", cx);
    let settings = Settings::new(it.store.clone());
    let kept = |it: &mut Opened| it.runtime.block_on(load_appearance(&settings)).unwrap();
    let release = it.hold_changes();
    for keys in ["cmd-, tab tab tab", "shift-tab"] {
        it.cx.simulate_keystrokes(keys);
        press_and_release(it.cx, "enter");
    }
    assert_eq!(kept(&mut it), Appearance::System);
    drop(release);
    it.wait_for(kept, &Appearance::Light);
}
