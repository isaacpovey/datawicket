mod connections;
mod objects;
mod pages;
mod saved_queries;
mod schema_changes;
mod scripts;
mod search;
mod structure;

use std::{cell::Cell, rc::Rc};

use datawicket_core::{connection::Environment, engine::Column, value::Value};
use datawicket_store::Tabs;
use datawicket_ui::{Icon, IconName};
use gpui::{Focusable, Modifiers, SharedString, TestAppContext, VisualTestContext, point, size};
use gpui_component::Root;

use tokio::{runtime::Runtime, sync::mpsc};
use tokio_util::sync::CancellationToken;

use super::*;
use crate::{
    actions,
    grid::{Grid, GridSetup, Layout},
    saved_tabs::{self, TabSaver},
    test_world::{World, press_and_release, wait_until},
};

fn enable_console_writes(cx: &mut VisualTestContext) {
    cx.update(|window, cx| {
        window.activate_window();
        // Back past Run to the read-only switch.
        window.focus_prev(cx);
        window.focus_prev(cx);
    });
    press_and_release(cx, "enter");
}

fn open_shell(
    layout: SavedLayout,
    cx: &mut TestAppContext,
) -> (
    Entity<Shell>,
    watch::Receiver<SavedLayout>,
    &mut VisualTestContext,
) {
    open_shell_on(World::new(&[]), layout, cx)
}

fn open_shell_on(
    world: World,
    layout: SavedLayout,
    cx: &mut TestAppContext,
) -> (
    Entity<Shell>,
    watch::Receiver<SavedLayout>,
    &mut VisualTestContext,
) {
    cx.update(|cx| {
        datawicket_ui::init(cx).unwrap();
        actions::init(cx);
    });
    let services = world.services(cx);
    services.names.update(cx, |names, cx| names.load(cx));
    cx.on_quit(move || drop(world));
    let (sender, saved) = watch::channel(layout);
    let mut shell = None;
    let (_, cx) = cx.add_window_view(|window, cx| {
        let content = cx.new(|cx| Shell::new((sender, services), window, cx));
        shell = Some(content.clone());
        Root::new(content, window, cx)
    });
    (shell.unwrap(), saved, cx)
}

fn query() -> SavedTab {
    SavedTab::new(TabKind::Console)
}

fn twenty_tabs() -> SavedLayout {
    SavedLayout {
        tabs: (0..20).map(|_| query()).collect(),
        active_tab: 19,
        ..SavedLayout::default()
    }
}

#[gpui::test]
fn shortcuts_open_reach_and_close_tabs(cx: &mut TestAppContext) {
    let (_, saved, cx) = open_shell(SavedLayout::default(), cx);
    cx.simulate_keystrokes("cmd-t cmd-t cmd-t cmd-1");
    assert_eq!(saved.borrow().tabs.len(), 3);
    assert_eq!(saved.borrow().active_tab, 0);

    let first = saved.borrow().tabs[0].clone();
    cx.simulate_keystrokes("cmd-w");
    assert_eq!(saved.borrow().tabs.len(), 2);
    assert!(!saved.borrow().tabs.contains(&first));
}

#[gpui::test]
fn a_panel_that_started_hidden_opens_at_its_saved_width(cx: &mut TestAppContext) {
    let (shell, _, cx) = open_shell(SavedLayout::default(), cx);
    cx.simulate_keystrokes("alt-cmd-b");
    let widths = shell.read_with(cx, |shell, cx| shell.details_split.read(cx).sizes().clone());
    assert_eq!(widths[1], SavedLayout::default().details.width);
}

/// Counts how often its details are built.
struct CountsDetails {
    built: Rc<Cell<usize>>,
    grid: Entity<Grid>,
}

impl CountsDetails {
    fn new(built: &Rc<Cell<usize>>, (window, cx): (&mut Window, &mut App)) -> Self {
        let setup = GridSetup {
            columns: vec![Column {
                name: "id".to_owned(),
                type_name: "int4".to_owned(),
            }],
            formats: &[],
            layout: Layout::Table,
            nested: crate::grid::Nested::Written,
        };
        let grid = cx.new(|cx| Grid::new(setup, window, cx));
        let rows = (0..9).map(|row| vec![Value::Int32(row)]).collect();
        grid.update(cx, |grid, cx| grid.push(rows, cx));
        Self {
            built: Rc::clone(built),
            grid,
        }
    }
}

impl View for CountsDetails {
    fn title(&self, _: &App) -> SharedString {
        "orders".into()
    }

    fn logo(&self, _: &App) -> Icon {
        IconName::Table.into()
    }

    fn environment(&self, _: &App) -> Option<Environment> {
        None
    }

    fn content(&self, _: &App) -> Content {
        Content::default()
    }

    fn focus(&self, window: &mut Window, cx: &mut App) {
        self.grid.focus_handle(cx).focus(window, cx);
    }

    fn lost_on_close(&self, _: &App) -> Option<SharedString> {
        None
    }

    fn render(&self, _: &mut Window, _: &mut App) -> AnyElement {
        self.grid.clone().into_any_element()
    }

    fn footer(&self, _: &mut Window, _: &mut App) -> Option<AnyElement> {
        None
    }

    fn details(&self, _: &mut Window, cx: &mut App) -> Option<AnyElement> {
        self.built.set(self.built.get() + 1);
        self.grid.read(cx).details(cx)
    }
}

fn open_counting(
    cx: &mut TestAppContext,
) -> (Rc<Cell<usize>>, Entity<Shell>, &mut VisualTestContext) {
    let (shell, _, cx) = open_shell(SavedLayout::default(), cx);
    let built = Rc::new(Cell::new(0));
    shell.update_in(cx, |shell, window, cx| {
        shell.tabs.open(OpenTab {
            view: Box::new(CountsDetails::new(&built, (window, cx))),
            ..OpenTab::new(&query(), &shell.services.clone(), (window, cx))
        });
        cx.notify();
    });
    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();
    (built, shell, cx)
}

#[gpui::test]
fn details_are_built_only_while_their_panel_is_shown(cx: &mut TestAppContext) {
    let (built, _, cx) = open_counting(cx);
    assert_eq!(built.get(), 0);

    cx.simulate_keystrokes("alt-cmd-b");
    assert!(built.get() > 0);
}

#[gpui::test]
fn open_details_follow_the_selection(cx: &mut TestAppContext) {
    let (built, shell, cx) = open_counting(cx);
    cx.simulate_keystrokes("alt-cmd-b");
    shell.update_in(cx, |shell, window, cx| shell.focus_active_tab(window, cx));
    cx.run_until_parked();
    let mut steps = vec![built.get()];
    for key in ["down", "down", "cmd-a"] {
        cx.simulate_keystrokes(key);
        steps.push(built.get());
    }
    let table = shell.read_with(cx, |shell, cx| shell.details_split.read(cx).sizes()[0]);
    cx.simulate_click(point(px(248.) + table / 2., px(300.)), Modifiers::none());
    steps.push(built.get());
    assert!(
        steps.is_sorted_by(|before, after| before < after),
        "{steps:?}"
    );
}

#[gpui::test]
fn the_buttons_stay_in_the_window_however_many_tabs_are_open(cx: &mut TestAppContext) {
    let (_, saved, cx) = open_shell(twenty_tabs(), cx);
    cx.simulate_resize(size(px(880.), px(520.)));
    cx.run_until_parked();
    cx.simulate_click(point(px(880. - 26.), px(22.)), Modifiers::none());
    assert!(saved.borrow().details.is_shown());
}

#[gpui::test]
fn the_tab_in_front_or_with_the_keyboard_is_scrolled_into_view(cx: &mut TestAppContext) {
    let (shell, _, cx) = open_shell(twenty_tabs(), cx);
    cx.update(|window, _| window.activate_window());
    let assert_visible = |cx: &mut VisualTestContext, position| {
        let scroll = shell.read_with(cx, |shell, _| shell.tab_scroll.clone());
        let tab = scroll.bounds_for_item(position).unwrap() + scroll.offset();
        assert_eq!(scroll.bounds().intersect(&tab), tab, "tab {position}");
    };
    assert_visible(cx, 19);
    cx.simulate_keystrokes("cmd-1");
    assert_visible(cx, 0);
    cx.simulate_keystrokes("cmd-t");
    assert_visible(cx, 20);
    cx.simulate_keystrokes("cmd-w");
    assert_visible(cx, 19);

    shell.update_in(cx, |shell, window, cx| {
        let first = shell.tabs.iter().next().unwrap();
        first.focus.focus(window, cx);
    });
    cx.run_until_parked();
    assert_visible(cx, 0);
}

#[gpui::test]
fn closing_with_no_tabs_left_closes_the_window(cx: &mut TestAppContext) {
    let (_, _, cx) = open_shell(SavedLayout::default(), cx);
    cx.simulate_keystrokes("cmd-t cmd-w");
    assert_eq!(cx.windows().len(), 1);
    cx.simulate_keystrokes("cmd-w");
    assert_eq!(cx.windows().len(), 0);
}

#[gpui::test]
fn a_tab_with_text_closes_only_after_a_yes(cx: &mut TestAppContext) {
    let with_text = SavedTab {
        text: "select 1".into(),
        ..query()
    };
    let layout = SavedLayout {
        tabs: vec![with_text, query()],
        ..SavedLayout::default()
    };
    let (_, saved, cx) = open_shell(layout, cx);
    cx.update(|window, _| window.activate_window());
    let mut answer = |keys: &str| {
        cx.simulate_keystrokes("cmd-w");
        wait_until(cx, |cx| {
            cx.update(|window, cx| window.has_active_dialog(cx))
        });
        cx.simulate_keystrokes(keys);
        press_and_release(cx, "enter");
        wait_until(cx, |cx| {
            cx.update(|window, cx| !window.has_active_dialog(cx))
        });
        saved.borrow().tabs.len()
    };
    assert_eq!(answer("escape"), 2);
    assert_eq!(answer("tab"), 1);
    cx.simulate_input("select 2");
    assert_eq!(saved.borrow().tabs[0].text.to_string(), "select 2");
}

/// The tabs in the store once everything that was shown is saved.
async fn after_quitting(tabs: &Tabs, layout: watch::Receiver<SavedLayout>) -> Vec<SavedTab> {
    let (failures, _) = mpsc::channel(1);
    let finish = CancellationToken::new();
    finish.cancel();
    let saver = TabSaver {
        tabs: tabs.clone(),
        saved: saved_tabs::load(tabs).await.unwrap().tabs,
        layout,
        finish,
        failures,
    };
    saver.save_changes().await.unwrap();
    saved_tabs::load(tabs).await.unwrap().tabs
}

#[gpui::test]
fn a_tab_is_back_after_a_restart_until_somebody_closes_it(cx: &mut TestAppContext) {
    let runtime = Runtime::new().unwrap();
    let world = World::new(&[]);
    let tabs = Tabs::new(world.store.clone());
    let (_, saved, cx) = open_shell_on(world, SavedLayout::default(), cx);
    cx.update(|window, _| window.activate_window());
    cx.simulate_keystrokes("cmd-t");
    cx.simulate_input("select 1");
    let restored = runtime.block_on(after_quitting(&tabs, saved));
    assert_eq!(restored.len(), 1);

    let layout = SavedLayout {
        tabs: restored,
        ..SavedLayout::default()
    };
    let (_, saved, cx) = open_shell(layout, cx);
    cx.update(|window, _| window.activate_window());
    assert_eq!(saved.borrow().tabs[0].text.to_string(), "select 1");
    cx.simulate_input("0");
    assert_eq!(saved.borrow().tabs[0].text.to_string(), "0select 1");

    cx.simulate_keystrokes("cmd-w");
    let is_asked =
        |cx: &mut VisualTestContext| cx.update(|window, cx| window.has_active_dialog(cx));
    wait_until(cx, is_asked);
    cx.simulate_keystrokes("tab");
    press_and_release(cx, "enter");
    wait_until(cx, |cx| !is_asked(cx));
    assert_eq!(runtime.block_on(after_quitting(&tabs, saved)), []);
}

#[gpui::test]
fn the_editor_gets_the_focus_of_a_control_that_goes_away(cx: &mut TestAppContext) {
    let world = World::new(&[Environment::Production]);
    let layout = SavedLayout {
        tabs: vec![SavedTab {
            connection: Some(world.connections[0].id),
            ..query()
        }],
        ..SavedLayout::default()
    };
    let (_, saved, cx) = open_shell_on(world, layout, cx);
    enable_console_writes(cx);
    cx.simulate_input("select 1");
    assert_eq!(saved.borrow().tabs[0].text.to_string(), "select 1");
}

#[gpui::test]
fn a_new_window_starts_as_the_last_one_ended(cx: &mut TestAppContext) {
    let layout = SavedLayout {
        tabs: vec![query(), query()],
        active_tab: 1,
        ..SavedLayout::default()
    };
    let (_, saved, cx) = open_shell(layout.clone(), cx);
    cx.simulate_keystrokes("cmd-b alt-cmd-b");
    let saved = saved.borrow();
    assert_eq!(saved.tabs, layout.tabs);
    assert_eq!(saved.active_tab, 1);
    assert_eq!(saved.sidebar, layout.sidebar.toggled());
    assert_eq!(saved.details, layout.details.toggled());
}

#[gpui::test]
fn closing_a_background_tab_keeps_the_active_query(cx: &mut TestAppContext) {
    let (shell, saved, cx) = open_shell(SavedLayout::default(), cx);
    cx.update(|window, _| window.activate_window());
    cx.simulate_keystrokes("cmd-t cmd-t cmd-t");
    cx.run_until_parked();
    let active = saved.borrow().tabs[2].id;
    let scroll = shell.read_with(cx, |shell, _| shell.tab_scroll.clone());
    let first = scroll.bounds_for_item(0).unwrap() + scroll.offset();
    let close = point(first.right() - px(16.), first.center().y);
    cx.simulate_mouse_move(close, None, Modifiers::none());
    cx.simulate_click(close, Modifiers::none());
    cx.run_until_parked();
    assert_eq!(saved.borrow().tabs.len(), 2);
    assert_eq!(saved.borrow().tabs[saved.borrow().active_tab].id, active);
}

#[gpui::test]
fn new_query_uses_the_sidebar_connection(cx: &mut TestAppContext) {
    let world = World::new(&[Environment::Development, Environment::Production]);
    let (shell, saved, cx) = open_shell_on(world, SavedLayout::default(), cx);
    cx.simulate_keystrokes("cmd-t");
    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();
    let (chosen, button) = shell.read_with(cx, |shell, cx| {
        let connections = shell.services.known.read(cx).tree.in_order();
        (
            connections[1].id,
            shell.connections.read(cx).query_button(1),
        )
    });
    cx.simulate_click(button, Modifiers::none());
    cx.run_until_parked();
    assert_eq!(saved.borrow().tabs.len(), 2);
    assert_eq!(saved.borrow().tabs[1].connection, Some(chosen));
}
