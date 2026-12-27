//! The view on a server that is not there: what somebody presses, and what is asked and saved.

mod browsing;
mod documents;
mod editing;
mod following;
mod leaving;
mod on_servers;
mod routing;
mod saving;

use std::{cell::RefCell, rc::Rc};

use datawicket_core::{
    browse::Test,
    catalog::{Field, ObjectKind, PathKind, Relation, RelationSource, TypeShare},
    connection::{Connection, Environment},
    edit::{FieldChange, RowChange},
    engine::Column,
    value::Value,
};
use gpui::{AppContext, Entity, TestAppContext, VisualTestContext};
use gpui_component::{Root, WindowExt};

use super::*;
use crate::{
    actions,
    grid::is_no_value,
    test_world::{World, press_and_release, script_connection, wait_until},
};

/// The rows of "orders" in a window of their own.
struct Opened<'a> {
    world: World,
    view: Entity<DataView>,
    /// What it asked the window to do.
    asked: Rc<RefCell<Vec<DataEvent>>>,
    /// Work of the app that goes on for as long as it runs.
    lasting: usize,
    cx: &'a mut VisualTestContext,
}

fn table(name: &str) -> ObjectRef {
    ObjectRef {
        kind: ObjectKind::Table,
        path: ["shop", "public", name].map(str::to_owned).to_vec(),
    }
}

fn carts() -> ObjectRef {
    ObjectRef {
        kind: ObjectKind::Collection,
        path: ["activity", "carts"].map(str::to_owned).to_vec(),
    }
}

fn field(name: &str) -> Field {
    Field {
        path: vec![name.to_owned()],
        types: vec![TypeShare {
            name: "text".to_owned(),
            share: 1.,
        }],
        nullable: true,
        default: None,
        in_primary_key: name == "id" || name == "_id",
        presence: 1.,
        path_kind: PathKind::OneField,
        mixed: None,
        examples: vec![],
        range: None,
        allowed_values: vec![],
        comment: None,
    }
}

fn detail(object: ObjectRef, fields: Vec<Field>) -> ObjectDetail {
    ObjectDetail {
        object,
        estimated_rows: Some(1_840),
        size_bytes: None,
        comment: None,
        fields,
        indexes: Some(vec![]),
        relations: vec![],
        constraints: vec![],
        sampled_documents: None,
    }
}

/// A status is one of three, and a customer has orders.
fn orders() -> ObjectDetail {
    let status = Field {
        allowed_values: ["pending", "paid", "sent"].map(str::to_owned).to_vec(),
        ..field("status")
    };
    let fields = vec![field("id"), field("customer_id"), status, field("note")];
    let customer = Relation {
        name: "orders_customer".to_owned(),
        source: RelationSource::Declared,
        from: table("orders"),
        from_fields: vec!["customer_id".to_owned()],
        to: table("customers"),
        to_fields: vec!["id".to_owned()],
    };
    ObjectDetail {
        relations: vec![customer],
        ..detail(table("orders"), fields)
    }
}

fn text(text: &str) -> Value {
    Value::Text(text.to_owned())
}

/// The id, the customer, the status and the note.
fn order(id: i32) -> Vec<Value> {
    let customer = Value::Int32(id % 10);
    vec![Value::Int32(id), customer, text("pending"), Value::Null]
}

fn world(environment: Environment, rows: i32) -> World {
    let world = World::new(&[environment]);
    let column = |name: &str| Column {
        name: name.to_owned(),
        type_name: "text".to_owned(),
    };
    let columns = ["id", "customer_id", "status", "note"].map(column);
    let database = &world.database;
    *database.details.lock().unwrap() = vec![orders()];
    *database.rows.columns.lock().unwrap() = Some(columns.to_vec());
    *database.rows.rows.lock().unwrap() = (1..=rows).map(order).collect();
    *database.rows.order_at_first.lock().unwrap() = Some(Sort {
        path: vec!["id".to_owned()],
        descending: true,
    });
    world
}

fn open(world: World, object: ObjectRef, cx: &mut TestAppContext) -> Opened<'_> {
    open_where(world, (object, vec![]), cx)
}

fn open_where(
    world: World,
    (object, conditions): (ObjectRef, Vec<Condition>),
    cx: &mut TestAppContext,
) -> Opened<'_> {
    cx.update(|cx| {
        datawicket_ui::init(cx).unwrap();
        actions::init(cx);
    });
    let services = world.services(cx);
    let lasting = world.work_on_its_way();
    let known = services.known.clone();
    let known = known.read_with(cx, |known, _| {
        known.find(world.connections[0].id).unwrap().clone()
    });
    let mut view = None;
    let (_, cx) = cx.add_window_view(|window, cx| {
        let asked = (&known, object, conditions);
        let opened = cx.new(|cx| DataView::new(asked, services, (window, cx)));
        view = Some(opened.clone());
        Root::new(opened, window, cx)
    });
    let view = view.unwrap();
    let asked = Rc::<RefCell<Vec<_>>>::default();
    let heard = asked.clone();
    cx.update(|window, cx| {
        window.activate_window();
        view.focus_handle(cx).focus(window, cx);
        let hear = move |_, event: &DataEvent, _: &mut App| heard.borrow_mut().push(event.clone());
        cx.subscribe(&view, hear).detach();
    });
    Opened {
        world,
        view,
        asked,
        lasting,
        cx,
    }
}

/// With its rows there, and what the server knows about them.
fn open_ready(world: World, object: ObjectRef, cx: &mut TestAppContext) -> Opened<'_> {
    let mut it = open(world, object, cx);
    it.wait_for(|view| view.shown.is_some() && view.detail().is_some());
    it
}

fn open_orders(rows: i32, cx: &mut TestAppContext) -> Opened<'_> {
    open_ready(world(Environment::Development, rows), table("orders"), cx)
}

impl Opened<'_> {
    fn read<T>(&mut self, read: impl FnOnce(&DataView, &App) -> T) -> T {
        self.view.read_with(self.cx, read)
    }

    fn act(&mut self, act: impl FnOnce(&mut DataView, InWindow<'_, '_>)) {
        self.view
            .update_in(self.cx, |view, window, cx| act(view, (window, cx)));
        self.cx.run_until_parked();
    }

    fn press(&mut self, keys: &'static str) {
        self.cx.simulate_keystrokes(keys);
        self.cx.run_until_parked();
    }

    #[track_caller]
    fn wait_for(&mut self, is_true: impl Fn(&DataView) -> bool) {
        let view = self.view.clone();
        wait_until(self.cx, |cx| view.read_with(cx, |view, _| is_true(view)));
    }

    #[track_caller]
    fn wait_until_read(&mut self) {
        self.wait_for(|view| view.reading.is_none());
    }

    #[track_caller]
    fn wait_until_saved(&mut self) {
        self.wait_for(|view| view.saving.is_none() && view.reading.is_none());
    }

    /// Until nothing is on its way that could still do harm.
    #[track_caller]
    fn let_answers_come(&mut self) {
        self.let_all_come_but(0);
    }

    /// The same, while so many questions are held.
    #[track_caller]
    fn let_all_come_but(&mut self, held: usize) {
        let most = self.lasting + held;
        loop {
            wait_until(self.cx, |_| self.world.work_on_its_way() <= most);
            self.cx.run_until_parked();
            if self.world.work_on_its_way() <= most {
                return;
            }
        }
    }

    /// Answers these questions one after the other, by their place in what was asked.
    #[track_caller]
    fn answer_in_order(&mut self, questions: [usize; 2]) {
        let [first, second] = questions;
        self.world.database.rows.release(first);
        self.let_all_come_but(1);
        self.world.database.rows.release(second);
        self.let_answers_come();
    }

    /// What is saved has to be there to read before.
    #[track_caller]
    fn wait_for_plan(&mut self) {
        self.wait_for(|view| !matches!(view.planned.plan, plan::Plan::Asking { .. }));
    }

    #[track_caller]
    fn save(&mut self) {
        self.wait_for_plan();
        self.press("cmd-s");
    }

    fn rows(&mut self) -> Vec<Vec<Value>> {
        self.read(|view, cx| {
            let Some(shown) = &view.shown else {
                return vec![];
            };
            let rows = (0..shown.sheet.len(cx)).filter_map(|row| shown.sheet.row(row, cx));
            rows.map(|row| row.to_vec()).collect()
        })
    }

    fn ids(&mut self) -> Vec<Value> {
        let rows = self.rows().into_iter();
        rows.map(|mut row| row.remove(0)).collect()
    }

    /// Selects a cell as a click does.
    fn select(&mut self, row: usize, path: &[usize]) {
        let path = path.to_vec();
        self.act(|view, (window, cx)| {
            let sheet = view.shown.as_ref().unwrap().sheet.clone();
            sheet.focus_handle(cx).focus(window, cx);
            sheet.select(&spot::Spot { row, path }, cx);
        });
    }

    /// Types over what is there, and takes it.
    fn type_in(&mut self, (row, path): (usize, &[usize]), typed: &str) {
        self.select(row, path);
        self.press("enter");
        self.press("cmd-a");
        self.cx.simulate_input(typed);
        self.press("enter");
    }

    /// The first press selects the first row.
    fn go_to_end(&mut self) {
        self.press("cmd-down cmd-down");
    }

    fn filter(&mut self, filter: &str) {
        self.act(|view, (window, cx)| {
            view.filter.show(filter, (window, cx));
            view.apply_filter((window, cx));
        });
    }

    fn notice(&mut self) -> String {
        self.read(|view, _| {
            let notice = view.notice.as_ref();
            notice.map(|it| it.words.to_string()).unwrap_or_default()
        })
    }

    fn changes(&mut self) -> usize {
        self.read(|view, _| view.changes.count())
    }

    fn saved(&self) -> Vec<RowChange> {
        let saves = self.world.database.rows.saved.lock().unwrap();
        let edits = saves.iter().flatten();
        edits.map(|edit| edit.change.clone()).collect()
    }

    /// What the server has.
    fn stored(&self) -> Vec<Vec<Value>> {
        self.world.database.rows.rows.lock().unwrap().clone()
    }

    fn store(&self, change: impl FnOnce(&mut Vec<Vec<Value>>)) {
        change(&mut self.world.database.rows.rows.lock().unwrap());
    }

    /// The filters it was asked with, in order.
    fn asked_with(&self) -> Vec<Option<String>> {
        let asked = self.world.database.rows.asked.lock().unwrap();
        asked.iter().map(|it| it.filter.clone()).collect()
    }

    fn asks(&self) -> usize {
        self.world.database.rows.asked.lock().unwrap().len()
    }

    fn change_connection(&self, change: impl FnOnce(&mut Connection)) {
        let mut connection = self.world.connections[0].clone();
        change(&mut connection);
        self.world.save(connection);
    }

    fn is_asked(&mut self) -> bool {
        has_question(self.cx)
    }

    fn refuse(&mut self) {
        self.answer(&["escape"]);
    }

    /// Return alone would not lose anything.
    fn agree(&mut self) {
        self.answer(&["tab", "enter"]);
    }

    #[track_caller]
    fn answer(&mut self, keys: &[&'static str]) {
        wait_until(self.cx, has_question);
        for key in keys {
            press_and_release(self.cx, key);
        }
        wait_until(self.cx, |cx| !has_question(cx));
    }
}

fn has_question(cx: &mut VisualTestContext) -> bool {
    cx.update(|window, cx| window.has_active_dialog(cx))
}

fn updated(id: i32, (name, before, after): (&str, Value, Value)) -> RowChange {
    RowChange::Update {
        key: vec![("id".to_owned(), Value::Int32(id))],
        fields: vec![FieldChange {
            path: vec![name.to_owned()],
            before,
            after,
        }],
    }
}
