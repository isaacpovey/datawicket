use datawicket_store::{SavedQueries, SavedQuery};
use tokio::sync::oneshot;

use super::{
    connections::{Opened, open, open_on},
    search::query_on,
    *,
};
use crate::test_world::press_at_once;

impl Opened<'_> {
    fn title(&mut self) -> String {
        self.shell.read_with(self.cx, |shell, cx| {
            shell.tabs.active().unwrap().view.title(cx).to_string()
        })
    }

    /// Name, text and whether it is for one connection.
    fn saved_queries(&mut self) -> Vec<(String, String, bool)> {
        let queries = SavedQueries::new(self.store.clone());
        let saved = self.runtime.block_on(queries.load()).unwrap();
        saved
            .into_iter()
            .map(|it| (it.name, it.source, it.connection.is_some()))
            .collect()
    }

    #[track_caller]
    fn wait_for_saved(&mut self, expected: &[(&str, &str, bool)]) {
        let expected = expected
            .iter()
            .map(|(name, source, is_for_one)| ((*name).into(), (*source).into(), *is_for_one))
            .collect();
        self.wait_for(Self::saved_queries, &expected);
    }

    /// Saves a new query under this name, and the keyboard is back in the editor afterwards.
    pub fn save_as(&mut self, name: &str) {
        self.cx.simulate_keystrokes("cmd-s");
        self.give_name(name);
    }

    fn give_name(&mut self, name: &str) {
        self.wait_for(Self::is_asked, &true);
        self.cx.simulate_input(name);
        self.cx.simulate_keystrokes("enter");
        self.wait_for(Self::is_asked, &false);
    }

    fn is_asked(&mut self) -> bool {
        self.cx.update(|window, cx| window.has_active_dialog(cx))
    }

    /// Nothing that is saved from now on gets to the store until the sender is used or dropped.
    pub fn hold_changes(&mut self) -> oneshot::Sender<()> {
        let (release, released) = oneshot::channel();
        let work = async move {
            released.await.ok();
            Ok(())
        };
        self.shell
            .read_with(self.cx, |shell, cx| shell.services.change(work, cx));
        release
    }

    fn open_page(&mut self) {
        self.search("> saved");
        self.cx.simulate_keystrokes("enter");
        self.cx.run_until_parked();
    }
}

#[gpui::test]
fn a_query_is_named_once_and_updated_from_then_on(cx: &mut TestAppContext) {
    let mut it = open("activity", cx);
    it.cx.simulate_keystrokes("cmd-t");
    it.cx.simulate_input("select 1");
    it.save_as("One");
    it.wait_for_saved(&[("One", "select 1", true)]);
    it.wait_for(Opened::title, &"One".to_owned());

    it.cx.simulate_input("0");
    it.cx.simulate_keystrokes("cmd-s");
    assert!(!it.is_asked());
    it.wait_for_saved(&[("One", "select 10", true)]);
    assert_eq!(it.consoles().len(), 1);
}

#[gpui::test]
fn saving_again_before_the_first_time_is_done_makes_one_query(cx: &mut TestAppContext) {
    let mut it = open("activity", cx);
    it.cx.simulate_keystrokes("cmd-t");
    it.cx.simulate_input("select 1");
    let release = it.hold_changes();
    it.save_as("One");
    it.cx.simulate_input("0");
    it.cx.simulate_keystrokes("cmd-s");
    assert!(!it.is_asked());
    drop(release);
    it.wait_for_saved(&[("One", "select 10", true)]);
}

#[gpui::test]
fn quitting_during_the_first_save_keeps_the_tab_on_its_query(cx: &mut TestAppContext) {
    let mut it = open("activity", cx);
    it.cx.simulate_keystrokes("cmd-t");
    it.cx.simulate_input("select 1");
    let release = it.hold_changes();
    it.save_as("One");
    let of_the_tab = it.layout.borrow().tabs[0].saved_query;
    drop(release);
    it.wait_for_saved(&[("One", "select 1", true)]);
    let queries = SavedQueries::new(it.store.clone());
    let saved = it.runtime.block_on(queries.load()).unwrap();
    assert_eq!(of_the_tab, Some(saved[0].id));
}

#[gpui::test]
fn a_query_that_could_not_be_saved_is_still_a_new_one(cx: &mut TestAppContext) {
    let world = World::new(&[]);
    world.refuse_changes_to("saved_queries");
    let mut it = open_on(world, "activity", cx);
    it.cx.simulate_keystrokes("cmd-t");
    it.cx.simulate_input("select 1");
    it.save_as("One");
    let changes = it
        .shell
        .read_with(it.cx, |shell, _| shell.services.saved.clone());
    it.runtime.block_on(changes.finish());
    it.cx.run_until_parked();
    assert_eq!(it.layout.borrow().tabs[0].saved_query, None);
    it.cx.simulate_keystrokes("cmd-s");
    it.wait_for(Opened::is_asked, &true);
}

#[gpui::test]
fn a_new_name_and_a_new_text_do_not_undo_each_other(cx: &mut TestAppContext) {
    let mut it = open("activity", cx);
    let query = SavedQuery {
        source: "0".to_owned(),
        ..query_on(None)
    };
    it.save_query(query);
    it.search("revenue");
    it.cx.simulate_keystrokes("enter");
    it.open_page();
    let to_console = "cmd-1";
    let save = |it: &mut Opened, digit: &str| {
        it.cx.simulate_keystrokes(to_console);
        it.cx.simulate_input(digit);
        it.cx.simulate_keystrokes("cmd-s");
    };
    let rename = |it: &mut Opened, name: &str| {
        it.cx.simulate_keystrokes("cmd-2 f2");
        it.give_name(name);
    };
    let release = it.hold_changes();
    save(&mut it, "1");
    rename(&mut it, "First");
    drop(release);
    it.wait_for_saved(&[("First", "10", false)]);

    let release = it.hold_changes();
    rename(&mut it, "Second");
    save(&mut it, "2");
    drop(release);
    it.wait_for_saved(&[("Second", "120", false)]);
}

#[gpui::test]
fn a_query_without_a_name_or_text_is_not_saved(cx: &mut TestAppContext) {
    let mut it = open("activity", cx);
    it.cx.simulate_keystrokes("cmd-t cmd-s");
    assert!(!it.is_asked());
    it.cx.simulate_input("select 1");
    it.cx.simulate_keystrokes("cmd-s");
    it.wait_for(Opened::is_asked, &true);
    it.cx.simulate_input("  ");
    it.cx.simulate_keystrokes("enter");
    it.cx.run_until_parked();
    assert!(it.is_asked());
    it.answer(&["escape"]);
    assert_eq!(it.saved_queries(), []);
}

#[gpui::test]
fn closing_asks_only_about_what_is_not_saved(cx: &mut TestAppContext) {
    let mut it = open("activity", cx);
    let query = query_on(None);
    it.save_query(query);
    for typed in ["", "0"] {
        it.search("revenue");
        it.cx.simulate_keystrokes("enter");
        it.cx.simulate_input(typed);
        it.cx.simulate_keystrokes("cmd-w");
        it.cx.run_until_parked();
        assert_eq!(it.is_asked(), !typed.is_empty());
    }
}

#[gpui::test]
fn a_tab_is_still_the_saved_query_after_a_restart(cx: &mut TestAppContext) {
    let mut it = open("activity", cx);
    let query = query_on(None);
    it.save_query(query.clone());
    it.search("revenue");
    it.cx.simulate_keystrokes("enter");
    let tabs = Tabs::new(it.store.clone());
    let layout = it.layout.clone();
    let restored = it.runtime.block_on(after_quitting(&tabs, layout));
    assert_eq!(restored[0].saved_query, Some(query.id));
}

#[gpui::test]
fn saved_queries_are_renamed_and_deleted_on_their_page(cx: &mut TestAppContext) {
    let mut it = open("activity", cx);
    for name in ["Carts", "Orders"] {
        it.save_query(SavedQuery {
            name: name.to_owned(),
            source: "select 1".to_owned(),
            ..query_on(None)
        });
    }
    it.open_page();
    it.cx.simulate_keystrokes("down f2");
    it.give_name("Baskets");
    it.wait_for_saved(&[("Baskets", "select 1", false), ("Carts", "select 1", false)]);

    // Deletes what was typed first.
    it.cx.simulate_input("cart");
    it.cx.simulate_keystrokes("cmd-backspace");
    assert!(!it.is_asked());
    it.cx.simulate_keystrokes("up up cmd-backspace");
    it.answer(&["escape"]);
    assert_eq!(it.saved_queries().len(), 2);
    it.cx.simulate_keystrokes("cmd-backspace");
    it.answer(&["tab", "enter"]);
    it.wait_for_saved(&[("Carts", "select 1", false)]);
}

#[gpui::test]
fn return_opens_the_query_that_was_found_on_the_page(cx: &mut TestAppContext) {
    let mut it = open("activity", cx);
    let activity = it.connection("activity");
    let query = query_on(Some(activity));
    it.save_query(query.clone());
    it.save_query(SavedQuery {
        name: "Carts".to_owned(),
        ..query_on(None)
    });
    it.open_page();
    // Words in the text count too.
    it.cx.simulate_input("month rev");
    it.cx.simulate_keystrokes("enter");
    assert_eq!(it.consoles(), [(query.source, Some(activity))]);
    assert_eq!(it.database.sources(), [""; 0]);
}

#[gpui::test]
fn another_query_does_not_move_the_selection_on_the_page(cx: &mut TestAppContext) {
    let mut it = open("activity", cx);
    let query = query_on(None);
    it.save_query(query.clone());
    it.open_page();
    it.save_query(SavedQuery {
        name: "Carts".to_owned(),
        source: "select 1".to_owned(),
        ..query_on(None)
    });
    it.cx.simulate_keystrokes("enter");
    assert_eq!(it.consoles()[0].0, query.source);
}

#[gpui::test]
fn return_waits_for_the_queries_with_what_was_typed(cx: &mut TestAppContext) {
    let mut it = open("activity", cx);
    let query = query_on(None);
    it.save_query(query.clone());
    it.save_query(SavedQuery {
        name: "Carts".to_owned(),
        source: "select 1".to_owned(),
        ..query_on(None)
    });
    it.open_page();
    press_at_once(it.cx, "m o n t h enter");
    it.cx.run_until_parked();
    assert_eq!(it.consoles(), []);
    it.cx.simulate_keystrokes("enter");
    assert_eq!(it.consoles()[0].0, query.source);
}
