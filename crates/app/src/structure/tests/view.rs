use std::{cell::RefCell, rc::Rc, sync::Arc};

use datawicket_core::{
    catalog::{Constraint, Field, ObjectDetail, Relation},
    connection::{Connection, Environment},
    engine::EngineError,
};
use datawicket_postgres::PostgresEngine;
use gpui::{Modifiers, TestAppContext, VisualTestContext, point};
use gpui_component::Root;
use tokio::runtime::Runtime;

use super::{super::*, orders, table};
use crate::{
    actions,
    test_world::{FakeDatabase, OpenBrowser, World, wait_until, with_postgres::Server},
};

/// The structure of "orders" in a window of its own.
struct Opened<'a> {
    world: World,
    view: Entity<Structure>,
    /// What it asked the window to open.
    found: Rc<RefCell<Vec<OpenFound>>>,
    cx: &'a mut VisualTestContext,
}

fn world() -> World {
    let world = World::new(&[Environment::Production]);
    *world.database.details.lock().unwrap() = vec![orders()];
    world
}

fn open(world: World, object: ObjectRef, cx: &mut TestAppContext) -> Opened<'_> {
    cx.update(|cx| {
        datawicket_ui::init(cx).unwrap();
        actions::init(cx);
    });
    let services = world.services(cx);
    let known = services.known.clone();
    let known = known.read_with(cx, |known, _| known.tree.connections[0].clone());
    let mut view = None;
    let (_, cx) = cx.add_window_view(|window, cx| {
        let opened = cx.new(|cx| Structure::new((&known, object), services, (window, cx)));
        view = Some(opened.clone());
        Root::new(opened, window, cx)
    });
    let view = view.unwrap();
    let found = Rc::<RefCell<Vec<_>>>::default();
    let heard = found.clone();
    cx.update(|window, cx| {
        window.activate_window();
        view.update(cx, |view, cx| view.take_keyboard(window, cx));
        cx.subscribe(&view, move |_, event: &OpenFound, _| {
            heard.borrow_mut().push(event.clone());
        })
        .detach();
    });
    Opened {
        world,
        view,
        found,
        cx,
    }
}

impl Opened<'_> {
    fn read<T>(&mut self, read: impl FnOnce(&Structure) -> T) -> T {
        self.view.read_with(self.cx, |view, _| read(view))
    }

    fn is_shown(&mut self) -> bool {
        self.read(|view| view.shown.is_some())
    }

    #[track_caller]
    fn wait_for(&mut self, is_true: impl Fn(&Structure) -> bool) {
        let view = self.view.clone();
        wait_until(self.cx, |cx| view.read_with(cx, |view, _| is_true(view)));
    }

    #[track_caller]
    fn wait_for_answer(&mut self) {
        self.wait_for(|view| view.loading.is_none());
    }

    fn remedy(&mut self) -> Option<Remedy> {
        self.read(|view| view.trouble.clone()?.remedy)
    }

    fn change(&mut self, change: impl FnOnce(&mut Connection)) {
        let mut connection = self.world.connections[0].clone();
        change(&mut connection);
        self.world.save(connection);
    }

    fn asked(&self) -> usize {
        self.world.database.described.lock().unwrap().len()
    }

    fn put_right(&mut self) {
        let remedy = self.remedy().unwrap();
        self.view.update_in(self.cx, |view, window, cx| {
            view.put_right(&remedy, (window, cx));
        });
    }

    fn selected(&mut self) -> Option<String> {
        self.read(|view| {
            let shown = view.shown.as_ref()?;
            let detail = shown.content.detail()?;
            match shown.selected()? {
                Row::Field(at) => Some(detail.fields[at].path.join(".")),
                Row::Index(at) => Some(shown.content.indexes()[at].name.to_string()),
                Row::Title(_) | Row::Header(_) | Row::Nothing(_) | Row::Space => None,
            }
        })
    }

    fn copied(&mut self) -> Option<String> {
        self.cx.read_from_clipboard()?.text()
    }
}

#[gpui::test]
fn an_answer_from_before_the_connection_changed_is_dropped(cx: &mut TestAppContext) {
    let world = world();
    world.database.holds_details.send_replace(true);
    let mut it = open(world, table("orders"), cx);
    wait_until(it.cx, |_| {
        !it.world.database.described.lock().unwrap().is_empty()
    });
    it.change(|connection| connection.target.database = Some("archive".to_owned()));
    it.wait_for(|view| view.trouble.is_some());
    it.world.database.holds_details.send_replace(false);
    for _ in 0..20 {
        it.cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(!it.is_shown());
    // It asks only when somebody says so.
    assert_eq!((it.remedy(), it.asked()), (Some(Remedy::Reconnect), 1));

    it.put_right();
    it.wait_for_answer();
    assert!(it.is_shown());
    assert_eq!((it.remedy(), it.asked()), (None, 2));
}

#[gpui::test]
fn what_is_shown_goes_away_when_it_is_from_another_database(cx: &mut TestAppContext) {
    let mut it = open(world(), table("orders"), cx);
    it.wait_for_answer();
    it.change(|connection| connection.name = "shop two".to_owned());
    let view = it.view.clone();
    wait_until(it.cx, |cx| {
        view.read_with(cx, |view, cx| {
            view.known(cx).unwrap().saved.name == "shop two"
        })
    });
    assert!(it.is_shown());

    it.change(|connection| connection.target.database = Some("archive".to_owned()));
    it.wait_for(|view| view.shown.is_none());
    assert_eq!(it.remedy(), Some(Remedy::Reconnect));
}

#[gpui::test]
fn nothing_can_be_asked_of_a_deleted_connection(cx: &mut TestAppContext) {
    let mut it = open(world(), table("orders"), cx);
    it.wait_for_answer();
    let connection = it.world.connections[0].id;
    it.world
        .block_on(it.world.saved().delete(connection))
        .unwrap();
    it.wait_for(|view| view.trouble.is_some());
    assert_eq!((it.is_shown(), it.remedy()), (false, None));
    it.cx.simulate_keystrokes("cmd-r");
    it.cx.run_until_parked();
    assert_eq!(it.asked(), 1);
}

#[gpui::test]
fn a_failure_keeps_what_is_shown(cx: &mut TestAppContext) {
    let mut it = open(world(), table("orders"), cx);
    it.wait_for_answer();
    it.cx.simulate_keystrokes("down down");
    it.world.database.details.lock().unwrap().clear();
    it.cx.simulate_keystrokes("cmd-r");
    it.wait_for_answer();
    assert_eq!(
        (it.is_shown(), it.remedy()),
        (true, Some(Remedy::LoadAgain))
    );

    let mut newer = orders();
    newer.fields.remove(0);
    *it.world.database.details.lock().unwrap() = vec![newer];
    it.put_right();
    it.wait_for_answer();
    assert_eq!(it.remedy(), None);
    // The same column in another place.
    assert_eq!(it.selected().as_deref(), Some("customer_id"));
}

#[gpui::test]
fn the_keyboard_filters_selects_and_opens_the_linked_table(cx: &mut TestAppContext) {
    let mut it = open(world(), table("orders"), cx);
    it.wait_for_answer();
    it.cx.simulate_keystrokes("down");
    assert_eq!(it.selected().as_deref(), Some("id"));
    it.cx.simulate_keystrokes("enter");
    assert!(it.found.borrow().is_empty());

    it.cx.simulate_keystrokes("cmd-f");
    it.cx.simulate_input("store");
    it.cx.simulate_keystrokes("down");
    assert_eq!(it.selected().as_deref(), Some("store_id"));
    it.cx.simulate_keystrokes("enter");
    let expected = OpenFound {
        target: Target::Object(it.world.connections[0].id, table("stores")),
        open_as: OpenAs::Structure,
    };
    assert_eq!(*it.found.borrow(), [expected]);

    it.cx.simulate_keystrokes("escape down");
    assert_eq!(it.selected().as_deref(), Some("status"));
}

#[gpui::test]
fn a_table_is_copied_as_the_server_would_write_it(cx: &mut TestAppContext) {
    let source = "create table orders ();".to_owned();
    let world = world();
    *world.database.sources_of.lock().unwrap() = vec![(table("orders"), source.clone())];
    let mut it = open(world, table("orders"), cx);
    it.wait_for_answer();
    it.view.update(it.cx, |view, cx| view.copy_as_sql(cx));
    it.wait_for(|view| matches!(view.copying, Copying::Copied { .. }));
    assert_eq!(it.copied(), Some(source.clone()));

    it.world.database.sources_of.lock().unwrap().clear();
    it.view.update(it.cx, |view, cx| view.copy_as_sql(cx));
    it.wait_for(|view| view.not_copied.is_some());
    assert_eq!((it.copied(), it.remedy()), (Some(source), None));
}

#[gpui::test]
fn a_copy_does_not_hide_that_the_page_is_old(cx: &mut TestAppContext) {
    let world = world();
    let source = "create table orders ();".to_owned();
    *world.database.sources_of.lock().unwrap() = vec![(table("orders"), source)];
    let mut it = open(world, table("orders"), cx);
    it.wait_for_answer();
    it.world.database.details.lock().unwrap().clear();
    it.cx.simulate_keystrokes("cmd-r");
    it.wait_for_answer();
    it.view.update(it.cx, |view, cx| view.copy_as_sql(cx));
    it.wait_for(|view| matches!(view.copying, Copying::Copied { .. }));
    assert_eq!(it.remedy(), Some(Remedy::LoadAgain));
}

#[gpui::test]
fn a_function_shows_its_source(cx: &mut TestAppContext) {
    let function = ObjectRef {
        kind: ObjectKind::Function,
        ..table("refund(order_id bigint)")
    };
    let source = "create function refund(order_id bigint) returns void".to_owned();
    let world = world();
    *world.database.sources_of.lock().unwrap() = vec![(function.clone(), source.clone())];
    let mut it = open(world, function, cx);
    it.wait_for_answer();
    assert_eq!(it.read(Structure::page), Some(Page::Source));
    let text = it
        .view
        .read_with(it.cx, |view, cx| view.text.read(cx).value());
    assert_eq!(text, source);
    assert_eq!(it.asked(), 0);
}

#[gpui::test]
fn a_collection_is_sampled_again_on_request(cx: &mut TestAppContext) {
    let carts = ObjectRef {
        kind: ObjectKind::Collection,
        path: ["activity", "carts"].map(str::to_owned).to_vec(),
    };
    let sampled = |field| ObjectDetail {
        sampled_documents: Some(1_000),
        ..super::detail(carts.clone(), vec![super::column(field)])
    };
    let world = world();
    *world.database.details.lock().unwrap() = vec![sampled("total")];
    let mut it = open(world, carts.clone(), cx);
    it.wait_for_answer();
    assert_eq!(it.selected().as_deref(), Some("total"));

    *it.world.database.details.lock().unwrap() = vec![sampled("coupon")];
    let width = it.cx.update(|window, _| window.viewport_size().width);
    let sample_again = point(width - px(60.), px(22.));
    it.cx.simulate_click(sample_again, Modifiers::none());
    it.wait_for_answer();
    assert_eq!(it.asked(), 2);
    assert_eq!(it.selected().as_deref(), Some("coupon"));
}

#[gpui::test]
fn a_view_copies_the_definition_that_is_shown(cx: &mut TestAppContext) {
    let view = ObjectRef {
        kind: ObjectKind::View,
        ..table("order_totals")
    };
    let source = "create view order_totals as select 1 as total".to_owned();
    let world = world();
    let detail = super::detail(view.clone(), vec![super::column("total")]);
    *world.database.details.lock().unwrap() = vec![detail];
    *world.database.sources_of.lock().unwrap() = vec![(view.clone(), source.clone())];
    let mut it = open(world, view, cx);
    it.wait_for_answer();
    it.world.database.sources_of.lock().unwrap().clear();
    it.view.update_in(it.cx, |view, window, cx| {
        view.turn_to(Page::Definition, (window, cx));
        view.copy_as_sql(cx);
    });
    assert_eq!(it.copied(), Some(source.clone()));
    let text = it
        .view
        .read_with(it.cx, |view, cx| view.text.read(cx).value());
    assert_eq!(text, source);
}

/// The name does its best to end the statement that it is in.
const NAME: &str = r#"Orders"; drop table customers; --"#;
const TABLES: &str = r#"
    create type order_status as enum ('pending', 'it''s paid');
    create table customers (id int generated always as identity primary key);
    create table "Orders""; drop table customers; --" (
        id bigint generated always as identity primary key,
        "customer id" int not null references customers on delete cascade,
        status order_status not null default 'it''s paid',
        total numeric(12, 2) check (total >= 0),
        note text collate "C"
    );
    create index on "Orders""; drop table customers; --" (status, total desc) where total > 5;
"#;

fn a_copied_table_can_be_created_again(version: &str, cx: &mut TestAppContext) {
    let runtime = Runtime::new().unwrap();
    // Dropping the container needs it.
    let _entered = runtime.enter();
    let server = runtime.block_on(Server::start(version));
    runtime.block_on(server.execute(TABLES));
    let world = World::with_engine(
        vec![server.connection()],
        (
            Arc::new(FakeDatabase::default()),
            Arc::new(PostgresEngine::default()),
        ),
    );
    let mut it = open(world, table(NAME), cx);
    it.wait_for_answer();
    let before = it.made_of();
    let (fields, indexes, constraints, relations) = &before;
    assert_eq!((fields.len(), indexes.len()), (5, 2));
    assert_eq!((constraints.len(), relations.len()), (1, 1));

    let copied = it.copy_from_server();
    let quoted = format!("drop table \"{}\"", NAME.replace('"', "\"\""));
    runtime.block_on(server.execute(&quoted));
    runtime.block_on(server.execute(&copied));
    it.cx.simulate_keystrokes("cmd-r");
    it.wait_for_answer();
    assert_eq!(it.read(|view| view.trouble.clone()), None);
    assert_eq!(it.made_of(), before);
    // It also has what the details leave out, such as the collation and "on delete cascade".
    assert_eq!(it.copy_from_server(), copied);
}

impl Opened<'_> {
    fn copy_from_server(&mut self) -> String {
        self.view.update(self.cx, |view, cx| view.copy_as_sql(cx));
        self.wait_for(|view| matches!(view.copying, Copying::Copied { .. }));
        self.copied().unwrap()
    }

    /// Without sizes and scans, which say nothing about what the table is.
    fn made_of(&mut self) -> (Vec<Field>, Vec<String>, Vec<Constraint>, Vec<Relation>) {
        self.read(|view| {
            let detail = view.shown.as_ref().unwrap().content.detail().unwrap();
            let indexes = detail.indexes.iter().flatten();
            let indexes = indexes.map(|it| it.definition.clone());
            (
                detail.fields.clone(),
                indexes.collect(),
                detail.constraints.clone(),
                detail.relations.clone(),
            )
        })
    }
}

#[gpui::test]
#[cfg_attr(not(feature = "integration"), ignore = "it starts a container")]
fn a_copied_table_can_be_created_again_on_postgres_14(cx: &mut TestAppContext) {
    a_copied_table_can_be_created_again("14", cx);
}

#[gpui::test]
#[cfg_attr(not(feature = "integration"), ignore = "it starts a container")]
fn a_copied_table_can_be_created_again_on_postgres_18(cx: &mut TestAppContext) {
    a_copied_table_can_be_created_again("18", cx);
}

#[gpui::test]
fn a_sign_in_to_aws_can_be_cancelled_and_started_again(cx: &mut TestAppContext) {
    let world = world();
    *world.database.refuses.lock().unwrap() = Some(EngineError::AwsSessionExpired {
        profile: "reader".to_owned(),
    });
    let mut it = open(world, table("orders"), cx);
    it.wait_for_answer();

    let browser = OpenBrowser::default();
    let signs_in = it.read(|view| view.services.sign_in_to_aws.clone());
    it.view.update(it.cx, |view, _| {
        view.services.sign_in_to_aws = browser.sign_in()
    });
    it.put_right();
    it.cx.run_until_parked();
    it.cx.simulate_keystrokes("cmd-r");
    it.cx.run_until_parked();
    assert_eq!(browser.waiting(), 1);
    assert!(it.read(|view| view.signing_in.is_some()));
    it.cx.simulate_keystrokes("cmd-.");
    assert!(it.read(|view| view.signing_in.is_none()));
    wait_until(it.cx, |_| browser.waiting() == 0);

    it.view
        .update(it.cx, |view, _| view.services.sign_in_to_aws = signs_in);
    it.put_right();
    it.wait_for(|view| view.shown.is_some());
    assert_eq!(it.remedy(), None);
    assert!(it.read(|view| view.signing_in.is_none()));
}

#[gpui::test]
fn a_failed_sign_in_to_aws_is_not_hidden_by_an_earlier_question(cx: &mut TestAppContext) {
    let world = world();
    *world.database.refuses.lock().unwrap() = Some(EngineError::AwsSessionExpired {
        profile: "reader".to_owned(),
    });
    let mut it = open(world, table("orders"), cx);
    it.wait_for_answer();
    let failed = Err("nobody signed in".to_owned());
    it.view.update_in(it.cx, |view, window, cx| {
        view.load((window, cx));
        view.finish_signing_in(failed, (window, cx));
    });
    // Time for the answer to come.
    std::thread::sleep(Duration::from_millis(50));
    it.cx.run_until_parked();
    assert_eq!(it.remedy(), Some(Remedy::LoadAgain));
}
