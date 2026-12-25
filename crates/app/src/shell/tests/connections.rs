mod form;

use std::{sync::Arc, time::Duration};

use datawicket_core::{
    catalog::{CatalogObject, ObjectKind, ObjectRef},
    connection::Environment,
    engine::EngineError,
    seal::{Seal, Sealer},
};
use datawicket_secrets::SavedPassword;
use datawicket_store::{Connections, Item, OpenStore, Store};
use gpui::{Modifiers, MouseButton, MouseDownEvent, MouseUpEvent};

use super::*;
use crate::{
    services::SignInToAws,
    sidebar::{SavedConnections, tests::Status},
    test_world::{
        FakeDatabase, OpenBrowser, connection,
        outline::{named, outline, tree},
    },
};

const SAVED: &str = "
shop/
  shop local
  old/
    archive
activity
";

/// A window with the keyboard in the list of connections, and what is behind it.
pub(super) struct Opened<'a> {
    pub shell: Entity<Shell>,
    pub layout: watch::Receiver<SavedLayout>,
    pub database: Arc<FakeDatabase>,
    pub store: Store,
    pub saved: SavedConnections,
    pub runtime: Runtime,
    pub cx: &'a mut VisualTestContext,
}

pub(super) fn open<'a>(saved: &str, cx: &'a mut TestAppContext) -> Opened<'a> {
    open_on(World::new(&[]), saved, cx)
}

pub(super) fn open_on<'a>(world: World, saved: &str, cx: &'a mut TestAppContext) -> Opened<'a> {
    world.save_tree(&tree(saved));
    let database = Arc::clone(&world.database);
    let (store, saved) = (world.store.clone(), world.saved());
    let (shell, layout, cx) = open_shell_on(world, SavedLayout::default(), cx);
    cx.update(|window, _| window.activate_window());
    cx.simulate_keystrokes("cmd-0");
    Opened {
        shell,
        layout,
        database,
        store,
        saved,
        runtime: Runtime::new().unwrap(),
        cx,
    }
}

impl Opened<'_> {
    fn sidebar<T>(&mut self, read: impl FnOnce(&Sidebar, &App) -> T) -> T {
        self.shell
            .read_with(self.cx, |shell, cx| read(shell.connections.read(cx), cx))
    }

    pub fn rows(&mut self) -> Vec<String> {
        self.sidebar(Sidebar::listed)
    }

    pub fn statuses(&mut self) -> Vec<Status> {
        self.sidebar(|sidebar, _| sidebar.statuses())
    }

    fn outline(&mut self) -> String {
        let outline = self.shell.read_with(self.cx, |shell, cx| {
            outline(&shell.services.known.read(cx).tree)
        });
        outline.trim_end().to_owned()
    }

    #[track_caller]
    pub fn wait_for<T: PartialEq + std::fmt::Debug>(
        &mut self,
        mut read: impl FnMut(&mut Self) -> T,
        expected: &T,
    ) {
        for _ in 0..400 {
            self.cx.run_until_parked();
            if read(self) == *expected {
                return;
            }
            self.cx.executor().advance_clock(Duration::from_millis(5));
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(read(self), *expected);
    }

    #[track_caller]
    pub fn wait_for_rows(&mut self, expected: &[&str]) {
        let expected = expected.iter().map(|row| (*row).to_owned()).collect();
        self.wait_for(Self::rows, &expected);
    }

    #[track_caller]
    pub fn wait_for_outline(&mut self, expected: &str) {
        self.wait_for(Self::outline, &expected.to_owned());
    }

    pub fn item(&mut self, name: &str) -> Item {
        self.shell.read_with(self.cx, |shell, cx| {
            named(&shell.services.known.read(cx).tree, name)
        })
    }

    /// "Move to" is the fourth in the menu.
    fn move_to_first_folder(&mut self) {
        for keys in ["shift-f10", "down down down down right", "enter"] {
            self.cx.simulate_keystrokes(keys);
            self.cx.run_until_parked();
        }
    }

    pub fn answer(&mut self, keys: &[&'static str]) {
        let is_asked =
            |cx: &mut VisualTestContext| cx.update(|window, cx| window.has_active_dialog(cx));
        wait_until(self.cx, is_asked);
        for key in keys {
            press_and_release(self.cx, key);
        }
        wait_until(self.cx, |cx| !is_asked(cx));
    }
}

pub(super) fn table(name: &str) -> CatalogObject {
    CatalogObject {
        object: ObjectRef {
            kind: ObjectKind::Table,
            path: ["shop", "public", name].map(str::to_owned).to_vec(),
        },
        estimated_rows: Some(84_000),
        size_bytes: None,
    }
}

#[gpui::test]
fn the_keyboard_opens_a_connection_and_lists_its_tables(cx: &mut TestAppContext) {
    let mut it = open(SAVED, cx);
    *it.database.catalog.lock().unwrap() = vec![table("orders"), table("customers")];
    it.cx.simulate_keystrokes("down down enter");
    it.wait_for_rows(&[
        "v shop 2",
        "  shop local*",
        "  - orders",
        "  - customers",
        "  v old 1",
        "    archive",
        "activity",
    ]);
    it.cx.simulate_keystrokes("left");
    assert_eq!(it.rows()[1..3], ["  shop local*", "  v old 1"]);
    it.cx.simulate_keystrokes("left left");
    assert_eq!(it.rows(), ["> shop 2*", "activity"]);
    assert_eq!(it.layout.borrow().collapsed_folders.len(), 1);
}

#[gpui::test]
fn tables_that_look_alike_are_selected_one_by_one(cx: &mut TestAppContext) {
    let mut it = open("activity", cx);
    let in_schema = |schema: &str| {
        let mut orders = table("orders");
        orders.object.path[1] = schema.to_owned();
        orders
    };
    *it.database.catalog.lock().unwrap() = vec![
        table("public.orders"),
        in_schema("public"),
        in_schema("old"),
    ];
    it.cx.simulate_keystrokes("down enter");
    let names = [
        "activity*",
        "- public.orders",
        "- public.orders",
        "- old.orders",
    ];
    it.wait_for_rows(&names);
    it.cx.simulate_keystrokes("down down down");
    assert_eq!(it.rows()[3], "- old.orders*");
}

#[gpui::test]
fn typing_filters_the_list(cx: &mut TestAppContext) {
    let mut it = open(SAVED, cx);
    it.cx.simulate_keystrokes("a c t i v");
    assert_eq!(it.rows(), ["activity*"]);
    it.cx.simulate_keystrokes("escape o l d");
    let old = ["v shop 2", "  v old 1*", "    archive"];
    assert_eq!(it.rows(), old);
    it.cx.simulate_keystrokes("backspace backspace backspace");
    assert_eq!(it.rows().len(), 5);
}

#[gpui::test]
fn a_new_folder_is_named_where_it_appears(cx: &mut TestAppContext) {
    let mut it = open("activity", cx);
    it.cx.simulate_keystrokes("shift-cmd-n");
    it.wait_for_outline("activity\nNew folder/");
    it.cx.simulate_input("shop");
    it.cx.simulate_keystrokes("enter");
    it.wait_for_outline("activity\nshop/");
    // The keyboard is back in the list.
    it.cx.simulate_keystrokes("up f2");
    it.cx.simulate_input("carts");
    it.cx.simulate_keystrokes("enter");
    it.wait_for_outline("carts\nshop/");
    it.cx.simulate_keystrokes("f2");
    it.cx.simulate_input("not this");
    it.cx.simulate_keystrokes("escape");
    it.cx.run_until_parked();
    assert_eq!(it.rows(), ["carts*", "v shop 0"]);
}

#[gpui::test]
fn the_keyboard_moves_a_connection_into_and_out_of_a_folder(cx: &mut TestAppContext) {
    let mut it = open("activity\nshop/\n  orders", cx);
    it.cx.simulate_keystrokes("down alt-down");
    it.wait_for_outline("shop/\n  orders\nactivity");
    it.move_to_first_folder();
    it.wait_for_outline("shop/\n  orders\n  activity");
    it.cx.simulate_keystrokes("alt-up");
    it.wait_for_outline("shop/\n  activity\n  orders");
    it.cx.simulate_keystrokes("alt-up");
    it.wait_for_outline("activity\nshop/\n  orders");
}

#[gpui::test]
fn dragging_a_row_moves_it(cx: &mut TestAppContext) {
    let mut it = open("activity\nshop/\n  orders", cx);
    let (from, to) =
        it.sidebar(|sidebar, _| (sidebar.place_in_row(0, 0.5), sidebar.place_in_row(1, 0.5)));
    let started = from + point(px(9.), px(3.));
    it.cx
        .simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
    for place in [started, to] {
        it.cx
            .simulate_mouse_move(place, MouseButton::Left, Modifiers::none());
    }
    it.cx
        .simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
    it.wait_for_outline("shop/\n  orders\n  activity");
}

#[gpui::test]
fn deleting_a_connection_asks_first_and_deletes_its_password(cx: &mut TestAppContext) {
    let mut it = open("activity\norders", cx);
    let Item::Connection(id) = it.item("activity") else {
        panic!("not a connection");
    };
    let secrets = Arc::clone(&it.saved.secrets);
    let saved = SavedPassword {
        connection: id,
        password: "open sesame".into(),
    };
    it.runtime.block_on(secrets.set(saved)).unwrap();
    it.cx.simulate_keystrokes("down cmd-backspace");
    it.answer(&["escape"]);
    assert_eq!(it.rows(), ["activity*", "orders"]);
    it.cx.simulate_keystrokes("cmd-backspace");
    it.answer(&["tab", "enter"]);
    it.wait_for_rows(&["orders*"]);
    assert!(it.runtime.block_on(secrets.get(id)).unwrap().is_none());
}

#[gpui::test]
fn deleting_a_folder_keeps_what_is_in_it(cx: &mut TestAppContext) {
    let mut it = open(SAVED, cx);
    it.cx.simulate_keystrokes("down cmd-backspace");
    it.wait_for_outline("shop local\nold/\n  archive\nactivity");
}

#[gpui::test]
fn a_copy_is_below_its_original_and_has_its_password(cx: &mut TestAppContext) {
    let mut it = open("activity\norders", cx);
    let Item::Connection(id) = it.item("activity") else {
        panic!("not a connection");
    };
    let secrets = Arc::clone(&it.saved.secrets);
    let saved = SavedPassword {
        connection: id,
        password: "open sesame".into(),
    };
    it.runtime.block_on(secrets.set(saved)).unwrap();
    it.cx.simulate_keystrokes("down cmd-d");
    it.wait_for_outline("activity\nactivity copy\norders");
    let Item::Connection(copy) = it.item("activity copy") else {
        panic!("not a connection");
    };
    assert!(it.runtime.block_on(secrets.get(copy)).unwrap().is_some());
}

#[gpui::test]
fn quitting_can_wait_for_a_change(cx: &mut TestAppContext) {
    let it = open("activity", cx);
    let changes = it
        .shell
        .read_with(it.cx, |shell, _| shell.services.saved.clone());
    it.cx.simulate_keystrokes("down cmd-d");
    let saved = it.runtime.block_on(async {
        changes.finish().await;
        changes.store.load_tree().await.unwrap()
    });
    assert_eq!(saved.connections.len(), 2);
}

#[gpui::test]
fn a_failed_connection_says_so_and_opens_when_tried_again(cx: &mut TestAppContext) {
    let mut it = open("activity", cx);
    *it.database.refuses.lock().unwrap() = Some(EngineError::SignInRefused);
    it.cx.simulate_keystrokes("down enter");
    it.wait_for(|it| matches!(it.statuses()[..], [Status::Failed(_)]), &true);
    *it.database.refuses.lock().unwrap() = None;
    it.cx.simulate_keystrokes("enter");
    it.wait_for_rows(&["activity*", "(Empty)"]);
    assert_eq!(it.statuses(), [Status::Open]);
}

#[gpui::test]
fn an_expired_aws_session_is_signed_in_to_from_the_row(cx: &mut TestAppContext) {
    let mut it = open("activity", cx);
    let profile = "activity-prod-reader".to_owned();
    *it.database.refuses.lock().unwrap() = Some(EngineError::AwsSessionExpired {
        profile: profile.clone(),
    });
    it.cx.simulate_keystrokes("down enter");
    let expired = Status::NeedsAwsSignIn {
        profile: profile.clone(),
    };
    it.wait_for(Opened::statuses, &vec![expired]);
    assert_eq!(it.rows(), ["activity*", "(NeedsAwsSignIn)"]);
    it.cx.simulate_keystrokes("down enter");
    it.wait_for_rows(&["activity*", "(Empty)"]);
    assert_eq!(*it.database.signed_in_to.lock().unwrap(), [profile]);
}

impl Opened<'_> {
    /// "activity" with the line that offers to sign in to AWS.
    fn wait_for_offer(&mut self) {
        *self.database.refuses.lock().unwrap() = Some(EngineError::AwsSessionExpired {
            profile: "activity-prod-reader".to_owned(),
        });
        self.cx.simulate_keystrokes("down enter");
        self.wait_for_rows(&["activity*", "(NeedsAwsSignIn)"]);
    }

    fn sign_in_with(&mut self, sign_in: SignInToAws) {
        self.shell.update(self.cx, |shell, cx| {
            let sidebar = shell.connections.clone();
            sidebar.update(cx, |sidebar, _| sidebar.sign_in_with(sign_in));
        });
    }

    fn click_note(&mut self, click_count: usize) {
        let position = self.sidebar(|sidebar, _| sidebar.place_in_row(1, 0.5));
        let (button, modifiers) = (MouseButton::Left, Modifiers::none());
        self.cx.simulate_event(MouseDownEvent {
            position,
            modifiers,
            button,
            click_count,
            first_mouse: false,
        });
        self.cx.simulate_event(MouseUpEvent {
            position,
            modifiers,
            button,
            click_count,
        });
    }
}

#[gpui::test]
fn a_sign_in_to_aws_can_be_cancelled_from_the_row(cx: &mut TestAppContext) {
    let mut it = open("activity", cx);
    it.wait_for_offer();
    let browser = OpenBrowser::default();
    it.sign_in_with(browser.sign_in());
    let cancel: [fn(&mut Opened<'_>); 3] = [
        |it| it.cx.simulate_keystrokes("cmd-."),
        |it| it.cx.simulate_keystrokes("down enter"),
        |it| it.click_note(1),
    ];
    for cancel in cancel {
        it.cx.simulate_keystrokes("down enter");
        it.wait_for_rows(&["activity*", "(WaitingForBrowser)"]);
        assert_eq!(it.statuses(), [Status::WaitingForBrowser]);
        assert_eq!(browser.waiting(), 1);
        cancel(&mut it);
        it.wait_for_rows(&["activity*", "(NeedsAwsSignIn)"]);
        it.wait_for(|_| browser.waiting(), &0);
    }
}

#[gpui::test]
fn a_double_click_signs_in_to_aws_once(cx: &mut TestAppContext) {
    let mut it = open("activity", cx);
    it.wait_for_offer();
    let browser = OpenBrowser::default();
    it.sign_in_with(browser.sign_in());
    it.click_note(1);
    it.click_note(2);
    it.wait_for_rows(&["activity*", "(WaitingForBrowser)"]);
    it.click_note(1);
    it.click_note(2);
    it.wait_for_rows(&["activity*", "(NeedsAwsSignIn)"]);
}

#[gpui::test]
fn a_sign_in_to_aws_that_ends_as_it_is_cancelled_opens_nothing(cx: &mut TestAppContext) {
    let mut it = open("activity", cx);
    it.wait_for_offer();
    *it.database.refuses.lock().unwrap() = None;
    let (signed_in, is_signed_in) = std::sync::mpsc::channel();
    it.sign_in_with(Arc::new(move |_| {
        let signed_in = signed_in.clone();
        Box::pin(async move {
            signed_in.send(()).unwrap();
            Ok(())
        })
    }));
    it.shell.clone().update(it.cx, |shell, cx| {
        shell.connections.clone().update(cx, |sidebar, cx| {
            sidebar.press_note(cx);
            is_signed_in.recv().unwrap();
            // Time for the answer to reach the sidebar, which looks at it after this.
            std::thread::sleep(Duration::from_millis(50));
            sidebar.press_note(cx);
        });
    });
    it.cx.run_until_parked();
    assert_eq!(it.rows(), ["activity*", "(NeedsAwsSignIn)"]);
    assert_eq!(it.database.open_sessions(), 0);
}

#[gpui::test]
fn a_filter_finds_one_of_thousands_of_tables(cx: &mut TestAppContext) {
    let mut it = open("activity", cx);
    *it.database.catalog.lock().unwrap() = (0..5_000)
        .map(|number| table(&format!("orders_{number}")))
        .collect();
    it.cx.simulate_keystrokes("down enter");
    it.wait_for(|it| it.rows().len(), &5_001);
    it.cx.simulate_input("s_4999");
    assert_eq!(it.rows(), ["activity", "- orders_4999*"]);
}

/// Another program that writes to the database file.
struct SomebodyElse;

impl Sealer for SomebodyElse {
    fn seal(&self, _: &[u8]) -> Seal {
        Seal(vec![7; 32])
    }

    fn verify(&self, _: &[u8], _: &Seal) -> bool {
        true
    }
}

#[gpui::test]
fn a_connection_changed_outside_the_app_can_only_be_deleted(cx: &mut TestAppContext) {
    let world = World::new(&[]);
    let file = OpenStore {
        path: world.folder.path().join("datawicket.db"),
        sealer: Arc::new(SomebodyElse),
    };
    world.block_on(async {
        let store = Connections::new(Store::open(file).await.unwrap());
        store
            .create(connection(Environment::Production))
            .await
            .unwrap();
    });
    let mut it = open_on(world, "activity", cx);
    assert_eq!(it.rows(), ["activity", "changed outside"]);
    it.cx
        .simulate_keystrokes("down down enter cmd-e cmd-d f2 alt-up");
    it.cx.run_until_parked();
    assert_eq!(it.rows(), ["activity", "changed outside*"]);
    assert_eq!(it.layout.borrow().tabs, []);
    it.cx.simulate_keystrokes("cmd-backspace");
    it.answer(&["tab", "enter"]);
    it.wait_for_rows(&["activity*"]);
}
