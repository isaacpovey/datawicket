//! Tabs with rows: how they open, and that nothing typed in them is lost.

use std::{
    fs,
    sync::{Arc, atomic::Ordering},
    time::Duration,
};

use super::{
    connections::{Opened, open, open_on, table},
    *,
};
use crate::{
    agents::Guide,
    data::{OpenLinkedRow, TabEvent},
    main_window,
    test_world::connection,
};
use datawicket_core::catalog::ObjectDetail;
use datawicket_link::BRIDGE_NAME;

fn orders() -> Vec<Vec<Value>> {
    (1..=3)
        .map(|id| vec![Value::Int32(id), Value::Null])
        .collect()
}

/// "shop" with orders to change.
fn shop() -> World {
    let world = World::of(vec![connection(Environment::Development)]);
    let column = |name: &str| Column {
        name: name.to_owned(),
        type_name: String::new(),
    };
    let database = &world.database;
    *database.catalog.lock().unwrap() = vec![table("customers"), table("orders")];
    *database.details.lock().unwrap() = vec![super::structure::with_key(table("orders").object)];
    *database.rows.columns.lock().unwrap() = Some(["id", "note"].map(column).to_vec());
    *database.rows.rows.lock().unwrap() = orders();
    world
}

/// With its tables in the sidebar.
fn open_shop(cx: &mut TestAppContext) -> Opened<'_> {
    show_tables(open_on(shop(), "", cx))
}

fn show_tables(mut it: Opened<'_>) -> Opened<'_> {
    it.cx.simulate_keystrokes("down enter");
    it.wait_for_rows(&["shop*", "- customers", "- orders"]);
    it
}

impl Opened<'_> {
    fn in_front(&mut self) -> Option<InFront> {
        self.shell.read_with(self.cx, |shell, cx| {
            shell.connections.read(cx).in_front().cloned()
        })
    }

    /// Opens "orders" and gives its first row a note that is not saved.
    fn change_an_order(&mut self) {
        self.cx.simulate_keystrokes("down down enter");
        self.wait_for_structures((&["orders"], 0));
        let asked = |it: &mut Self| {
            let described = !it.database.described.lock().unwrap().is_empty();
            described && !it.database.rows.asked.lock().unwrap().is_empty()
        };
        self.wait_for(asked, &true);
        self.wait_for(Self::has_a_change, &true);
    }

    fn has_a_change(&mut self) -> bool {
        self.cx.simulate_keystrokes("cmd-down right enter");
        self.cx.simulate_input("call");
        self.cx.simulate_keystrokes("enter");
        self.cx.run_until_parked();
        self.shell.read_with(self.cx, |shell, cx| {
            let tab = shell.tabs.active().unwrap();
            tab.view.lost_on_close(cx).is_some()
        })
    }
}

#[gpui::test]
fn a_table_opens_with_its_rows_and_keeps_one_tab(cx: &mut TestAppContext) {
    let mut it = open_shop(cx);
    let shop = it.connection("shop");
    it.cx.simulate_keystrokes("down down enter");
    it.wait_for_structures((&["orders"], 0));
    it.wait_for(|it| it.database.rows.asked.lock().unwrap().len(), &1);
    let orders = InFront::Object(shop, table("orders").object);
    assert_eq!(it.in_front(), Some(orders.clone()));

    // Its structure is in the same tab, and so is still the same row in the sidebar.
    it.cx.simulate_keystrokes("cmd-0 alt-enter");
    it.wait_for_structures((&["orders"], 0));
    assert_eq!(it.in_front(), Some(orders.clone()));
    it.cx.simulate_keystrokes("cmd-0 up enter");
    it.wait_for_structures((&["orders", "customers"], 1));
    it.cx.simulate_keystrokes("cmd-1");
    assert_eq!(it.in_front(), Some(orders));
    it.cx.simulate_keystrokes("cmd-t");
    assert_eq!(it.in_front(), None);
}

#[gpui::test]
fn closing_a_tab_asks_before_it_loses_a_change(cx: &mut TestAppContext) {
    let mut it = open_shop(cx);
    it.change_an_order();
    it.cx.simulate_keystrokes("cmd-w");
    it.answer(&["escape"]);
    it.wait_for_structures((&["orders"], 0));
    it.cx.simulate_keystrokes("cmd-w");
    it.answer(&["tab", "enter"]);
    it.wait_for_structures((&[], 0));
    assert_eq!(it.database.rows.rows.lock().unwrap()[..], orders());
}

#[gpui::test]
fn the_window_and_the_app_ask_too_even_from_another_tab(cx: &mut TestAppContext) {
    let mut it = open_shop(cx);
    it.change_an_order();
    it.cx.simulate_keystrokes("cmd-t");
    for leaving in [Leaving::Window, Leaving::App] {
        let can_leave = it.shell.update_in(it.cx, |shell, window, cx| {
            shell.can_leave(leaving, (window, cx))
        });
        assert!(!can_leave);
        it.answer(&["escape"]);
    }
    it.cx.simulate_keystrokes("shift-cmd-w");
    it.answer(&["escape"]);
    // The way a click on the red button goes.
    assert!(!it.cx.simulate_close());
    it.answer(&["escape"]);
    it.wait_for_structures((&["orders"], 1));
}

/// In the window that the app itself opens.
fn open_shop_in_the_app(world: World, cx: &mut TestAppContext) -> Opened<'_> {
    cx.update(|cx| {
        datawicket_ui::init(cx).unwrap();
        actions::init(cx);
    });
    let services = world.services(cx);
    let (database, store, saved) = (
        Arc::clone(&world.database),
        world.store.clone(),
        world.saved(),
    );
    cx.on_quit(move || drop(world));
    let (sender, layout) = watch::channel(SavedLayout::default());
    cx.update(|cx| {
        main_window::init(sender, services, cx);
        main_window::open(cx);
    });
    cx.run_until_parked();
    let window = cx.windows()[0];
    let cx = VisualTestContext::from_window(window, cx).into_mut();
    let shell = cx.update(|window, cx| {
        let root = window.root::<Root>().flatten().unwrap();
        root.read(cx).view().clone().downcast::<Shell>().unwrap()
    });
    cx.simulate_keystrokes("cmd-0");
    show_tables(Opened {
        shell,
        layout,
        database,
        store,
        saved,
        runtime: Runtime::new().unwrap(),
        cx,
    })
}

#[gpui::test]
fn quitting_asks_before_it_loses_a_change(cx: &mut TestAppContext) {
    let world = shop();
    let quits = Arc::clone(&world.quits);
    let mut it = open_shop_in_the_app(world, cx);
    it.change_an_order();
    it.cx.dispatch_action(actions::Quit);
    it.answer(&["escape"]);
    assert_eq!(quits.load(Ordering::Relaxed), 0);
    it.cx.simulate_keystrokes("cmd-w");
    it.answer(&["tab", "enter"]);
    it.cx.dispatch_action(actions::Quit);
    it.cx.run_until_parked();
    assert_eq!(quits.load(Ordering::Relaxed), 1);
}

impl Opened<'_> {
    /// Once it is there, and no longer ignores what was meant for something else.
    fn click(&mut self, button: &'static str) {
        wait_until(self.cx, |cx| cx.debug_bounds(button).is_some());
        self.cx.executor().advance_clock(Duration::from_millis(600));
        self.cx.update(|window, _| window.refresh());
        self.cx.run_until_parked();
        let button = self.cx.debug_bounds(button).unwrap();
        self.cx.simulate_click(button.center(), Modifiers::none());
    }

    fn guide(&self) -> Entity<Guide> {
        self.shell
            .read_with(self.cx, |shell, _| shell.services.guide.clone())
    }

    fn is_installing(&mut self) -> bool {
        self.guide().read_with(self.cx, |guide, _| !guide.can_go())
    }

    /// Whether the guide has the keyboard, so nothing is above it.
    fn is_in_the_guide(&mut self) -> bool {
        let guide = self.guide();
        self.cx
            .update(|window, cx| guide.focus_handle(cx).contains_focused(window, cx))
    }
}

#[gpui::test]
fn quitting_asks_about_a_change_and_then_waits_for_an_install(cx: &mut TestAppContext) {
    let world = shop();
    world.write((BRIDGE_NAME, ""));
    // Until the test lets it.
    world.add_program((
        "codex",
        r#"while [ ! -e "$HOME/go on" ]; do sleep 0.01; done"#,
    ));
    let quits = Arc::clone(&world.quits);
    let go_on = world.folder.path().join("go on");
    let mut it = open_shop_in_the_app(world, cx);
    it.change_an_order();
    it.cx
        .update(|_, cx| cx.defer(|cx| main_window::open_page(Page::Agents, cx)));
    for button in ["Connect an agent", "Install Codex", "Make this change"] {
        it.click(button);
    }
    assert!(it.is_installing());

    // The second question takes the place of the first, so one answer is enough.
    for keys in [&["escape"][..], &["tab", "enter"]] {
        it.cx.dispatch_action(actions::Quit);
        it.cx.dispatch_action(actions::Quit);
        for key in keys {
            press_and_release(it.cx, key);
        }
        it.wait_for(Opened::is_in_the_guide, &true);
        assert_eq!(quits.load(Ordering::Relaxed), 0);
        assert!(it.is_installing());
    }
    // Asks nothing any more.
    it.cx.dispatch_action(actions::Quit);
    it.cx.run_until_parked();
    assert!(it.is_in_the_guide());
    fs::write(go_on, "").unwrap();
    it.wait_for(Opened::is_installing, &false);
    assert_eq!(quits.load(Ordering::Relaxed), 1);
}

#[gpui::test]
fn without_changes_nothing_is_asked(cx: &mut TestAppContext) {
    let it = open("shop", cx);
    it.cx.simulate_keystrokes("cmd-t");
    it.cx.simulate_input("select 1");
    let can_leave = it.shell.update_in(it.cx, |shell, window, cx| {
        shell.can_leave(Leaving::App, (window, cx))
    });
    assert!(can_leave);
}

#[gpui::test]
fn a_link_opens_the_other_table_at_its_row_and_a_query_opens_a_console(cx: &mut TestAppContext) {
    let mut it = open_shop(cx);
    let orders = ObjectDetail {
        relations: vec![super::structure::to_customers("id")],
        ..super::structure::with_key(table("orders").object)
    };
    *it.database.details.lock().unwrap() = vec![orders];
    it.cx.simulate_keystrokes("down down enter");
    let follow_link = |it: &mut Opened<'_>| {
        it.cx.simulate_keystrokes("cmd-1 cmd-up");
        it.cx.dispatch_action(OpenLinkedRow);
        it.cx.run_until_parked();
        it.structures()
    };
    let opened = ["orders", "customers"].map(str::to_owned).to_vec();
    it.wait_for(follow_link, &(opened, 1));
    let last_filter = |it: &mut Opened<'_>| {
        let asked = it.database.rows.asked.lock().unwrap();
        asked.last().and_then(|it| it.filter.clone())
    };
    it.wait_for(last_filter, &Some("id is Int32(1)".to_owned()));
    let query = "select * from customers".to_owned();
    it.shell.update_in(it.cx, |shell, window, cx| {
        let tab = match &shell.tabs.active().unwrap().purpose {
            Purpose::Object(tab) => tab.clone(),
            Purpose::Work(_) | Purpose::Form(_) | Purpose::Page(_) => panic!("it has rows"),
        };
        let connection = tab.read(cx).subject().0;
        let asked = TabEvent::OpenQuery(connection, query.clone());
        tab.update(cx, |_, cx| cx.emit(asked));
        window.refresh();
    });
    it.cx.run_until_parked();
    assert_eq!(it.consoles().pop().map(|(text, _)| text), Some(query));
    assert_eq!(it.database.sources(), [""; 0]);
}
