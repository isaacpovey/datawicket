use super::*;
use crate::{complete::mongo::tests::activity, data::resolving::Resolution, structure::Page};
use gpui::{Modifiers, point, px};

fn cart(id: i32, total: i32) -> Value {
    let named = |name: &str, value| (name.to_owned(), value);
    let price = Value::Document(vec![named("total", Value::Int32(total))]);
    Value::Document(vec![named("_id", Value::Int32(id)), named("price", price)])
}

impl Opened<'_> {
    fn open_price(&mut self, row: usize) {
        self.select(row, &[0, 1]);
        self.press("right");
    }

    /// Without taking it.
    fn type_document(&mut self, row: usize, typed: &str) {
        self.select(row, &[0]);
        self.act(|view, (window, cx)| view.edit_as_text((window, cx)));
        self.press("cmd-a");
        self.cx.simulate_input(typed);
    }

    /// The editor says why it does not take what is typed, and still has it.
    #[track_caller]
    fn is_still_typing(&mut self, typed: &str) {
        let (text, problem) = self.read(|view, cx| {
            let editor = view.editing.as_ref().unwrap().editor.read(cx);
            (editor.text(cx), editor.problem().is_some())
        });
        assert_eq!((text.as_str(), problem), (typed, true));
    }
}

fn open_carts(cx: &mut TestAppContext) -> Opened<'_> {
    open_ready(with_carts(), carts(), cx)
}

fn with_carts() -> World {
    let world = World::of(vec![script_connection(Environment::Development)]);
    let fields = vec![field("_id"), field("price")];
    *world.database.details.lock().unwrap() = vec![detail(carts(), fields)];
    let rows = (1..=3).map(|id| vec![cart(id, id * 100)]);
    *world.database.rows.rows.lock().unwrap() = rows.collect();
    world
}

#[gpui::test]
fn the_filter_box_suggests_fields_and_operators(cx: &mut TestAppContext) {
    let world = with_carts();
    *world.database.names.lock().unwrap() = Some(activity::names());
    *world.database.samples.lock().unwrap() = activity::sampled(1_000);
    let mut it = open_ready(world, carts(), cx);
    it.press("cmd-f");
    for (typed, first) in [("{ stat", "status"), ("{ status: { $i", "$in")] {
        let mut suggested = vec![];
        for _ in 0..200 {
            // The names and the fields may still be on their way.
            it.press("cmd-a backspace");
            it.cx.simulate_input(typed);
            it.let_answers_come();
            suggested = it.read(|view, cx| {
                let list = view.filter.completion.read(cx).list();
                let found = list.map(|list| list.found.iter().map(|it| it.label.clone()));
                found.map(Iterator::collect).unwrap_or_default()
            });
            if !suggested.is_empty() {
                break;
            }
        }
        assert_eq!(
            suggested.first().map(String::as_str),
            Some(first),
            "{typed}"
        );
    }
    it.press("tab");
    let written = it.read(|view, cx| view.filter.typed(cx));
    assert!(written.is_some_and(|it| it.starts_with("{ status: { $in")));
}

#[gpui::test]
fn a_nested_field_is_changed_by_its_path(cx: &mut TestAppContext) {
    let mut it = open_carts(cx);
    // The total in the price of the second one.
    it.open_price(1);
    it.type_in((1, &[0, 1, 0]), "250");
    assert_eq!(it.rows()[1], [cart(2, 250)]);
    let edits = it.read(|view, cx| view.with_rows(|rows| rows.edits(view.changes.now()), cx));
    let RowChange::Update { key, fields } = &edits.unwrap()[0].1.change else {
        panic!("it changes one field");
    };
    assert_eq!(key[..], [("_id".to_owned(), Value::Int32(2))]);
    assert_eq!(fields[0].path, ["price", "total"]);
}

#[gpui::test]
fn a_document_is_changed_as_text(cx: &mut TestAppContext) {
    let mut it = open_carts(cx);
    it.type_document(0, "{ _id: 1, price: { total: 100 }, note: 'call' }");
    it.press("cmd-enter");
    assert_eq!(it.changes(), 1);
    it.save();
    it.wait_until_saved();
    let Value::Document(fields) = &it.stored()[0][0] else {
        panic!("it is a document");
    };
    assert_eq!(fields[2], ("note".to_owned(), text("call")));

    // The id tells it from the others, so it stays.
    it.select(0, &[0, 0]);
    it.press("enter");
    assert!(it.read(|view, _| view.editing.is_none()));
}

#[gpui::test]
fn what_cannot_be_the_document_stays_in_the_editor(cx: &mut TestAppContext) {
    let mut it = open_carts(cx);
    for typed in ["{ _id: 9 }", "{ price: 1 }", "[1, 2]"] {
        it.type_document(0, typed);
        it.press("cmd-enter");
        it.is_still_typing(typed);
        it.act(|view, (window, cx)| assert!(!view.finish_typing((window, cx))));
        it.is_still_typing(typed);
        it.press("escape");
        assert!(!it.read(|view, _| view.has_unsaved()));
    }
    it.act(|view, (window, cx)| view.add_row((window, cx)));
    it.press("cmd-a");
    it.cx.simulate_input("[1, 2]");
    it.press("cmd-enter");
    it.is_still_typing("[1, 2]");
}

#[gpui::test]
fn a_conflict_waits_for_a_document_that_can_be_one(cx: &mut TestAppContext) {
    let mut it = open_carts(cx);
    it.open_price(1);
    it.type_in((1, &[0, 1, 0]), "250");
    it.store(|rows| rows[1] = vec![cart(2, 300)]);
    it.save();
    it.wait_for(|view| view.conflict.is_some());
    it.type_document(0, "{ _id: 9 }");
    it.act(|view, (window, cx)| view.resolve(Resolution::Theirs, (window, cx)));
    it.is_still_typing("{ _id: 9 }");
    assert!(it.read(|view, _| view.conflict.is_some()));
}

#[gpui::test]
fn a_new_document_is_typed_as_a_whole(cx: &mut TestAppContext) {
    let mut it = open_carts(cx);
    it.act(|view, (window, cx)| view.add_row((window, cx)));
    it.press("cmd-a");
    it.cx.simulate_input("{ _id: 4, price: { total: 5 } }");
    it.press("cmd-enter");
    it.save();
    it.wait_until_saved();
    assert_eq!(it.stored()[3], [cart(4, 5)]);
    assert_eq!(it.rows(), it.stored());
}

#[gpui::test]
fn a_field_that_no_query_can_name_makes_no_filter(cx: &mut TestAppContext) {
    let mut it = open_carts(cx);
    it.store(|rows| {
        let odd = ("a.b".to_owned(), Value::Int32(1));
        rows[0] = vec![Value::Document(vec![
            ("_id".to_owned(), Value::Int32(1)),
            odd,
        ])];
    });
    it.press("cmd-r");
    it.wait_until_read();
    it.select(0, &[0, 1]);
    assert_eq!(it.read(|view, cx| view.condition(Test::Is, cx)), None);
    it.select(1, &[0, 1, 0]);
    let path = it.read(|view, cx| Some(view.condition(Test::Is, cx)?.path));
    assert_eq!(path.unwrap(), ["price", "total"]);
}

#[gpui::test]
fn a_document_that_somebody_else_changed(cx: &mut TestAppContext) {
    let mut it = open_carts(cx);
    it.open_price(1);
    it.type_in((1, &[0, 1, 0]), "250");
    it.store(|rows| rows[1] = vec![cart(2, 300)]);
    it.save();
    it.wait_for(|view| view.conflict.is_some());
    it.act(|view, (window, cx)| view.resolve(Resolution::Mine, (window, cx)));
    it.save();
    it.wait_until_saved();
    assert_eq!(it.stored()[1], [cart(2, 250)]);
}

/// The fields after the id, in the one document there is.
fn open_with<'a>(fields: Vec<(&str, Value)>, cx: &'a mut TestAppContext) -> Opened<'a> {
    let mut it = open_carts(cx);
    it.store(|rows| *rows = vec![vec![with_id(fields)]]);
    it.press("cmd-r");
    it.wait_until_read();
    it
}

fn document(fields: Vec<(&str, Value)>) -> Value {
    let fields = fields.into_iter();
    Value::Document(fields.map(|(name, it)| (name.to_owned(), it)).collect())
}

fn with_id(fields: Vec<(&str, Value)>) -> Value {
    document([vec![("_id", Value::Int32(1))], fields].concat())
}

#[gpui::test]
fn what_somebody_else_changed_beside_mine_stays(cx: &mut TestAppContext) {
    let profile = |name: &str, city: &str| {
        vec![(
            "profile",
            document(vec![("name", text(name)), ("city", text(city))]),
        )]
    };
    let mut it = open_with(profile("Ada", "London"), cx);
    it.open_price(0);
    it.type_in((0, &[0, 1, 0]), "Grace");
    it.store(|rows| rows[0] = vec![with_id(profile("Alan", "Leeds"))]);
    it.save();
    it.wait_for(|view| view.conflict.is_some());
    it.act(|view, (window, cx)| view.resolve(Resolution::Mine, (window, cx)));
    it.wait_for_plan();
    it.save();
    it.wait_until_saved();
    assert_eq!(it.stored(), [[with_id(profile("Grace", "Leeds"))]]);
}

#[gpui::test]
fn the_items_of_a_list_keep_their_types(cx: &mut TestAppContext) {
    let tags = |first: &str| {
        let items = vec![text(first), Value::Int32(7), Value::Bool(true)];
        vec![("tags", Value::Array(items))]
    };
    let mut it = open_with(tags("a"), cx);
    it.select(0, &[0, 1]);
    it.press("enter");
    let typed = it.read(|view, cx| view.editing.as_ref().unwrap().editor.read(cx).text(cx));
    it.press("cmd-a");
    it.cx.simulate_input(&typed.replace('a', "b"));
    it.press("cmd-enter");
    assert_eq!(it.rows()[0], [with_id(tags("b"))]);
}

#[gpui::test]
fn a_refresh_keeps_the_field_selected_and_not_its_place(cx: &mut TestAppContext) {
    let mut it = open_carts(cx);
    it.open_price(1);
    it.select(1, &[0, 1, 0]);
    it.store(|rows| {
        rows.insert(0, vec![cart(9, 9)]);
        rows[2] = vec![document(vec![
            ("_id", Value::Int32(2)),
            ("note", text("new")),
            (
                "price",
                document(vec![("tax", Value::Null), ("total", Value::Int32(200))]),
            ),
        ])];
    });
    it.press("cmd-r");
    it.wait_until_read();
    let selected = it.read(|view, cx| view.shown.as_ref().unwrap().sheet.selected(cx));
    // What is new in a document is folded, and the price would be more than was selected.
    let expected = spot::Spot {
        row: 2,
        path: vec![0],
    };
    assert_eq!(selected, Some(expected));

    // Sorted or filtered, nothing is selected before somebody does.
    it.filter("_id is Int32(2)");
    it.wait_until_read();
    it.press("cmd-backspace");
    assert_eq!(it.changes(), 0);
}

#[gpui::test]
fn a_collection_has_its_schema_and_its_indexes_a_click_away(cx: &mut TestAppContext) {
    let it = open_carts(cx);
    for x in (20_u16..300).step_by(10) {
        let place = point(px(f32::from(x)), px(22.));
        it.cx.simulate_click(place, Modifiers::none());
    }
    let mut turned = it.asked.borrow().clone();
    turned.dedup();
    let pages = [Page::Schema, Page::Indexes].map(DataEvent::TurnTo);
    assert_eq!(turned, pages);
}

#[gpui::test]
fn a_document_save_and_conflict_use_the_primary(cx: &mut TestAppContext) {
    let world = with_carts();
    let mut saved = world.connections[0].clone();
    saved.target.options.push((
        datawicket_core::connection::READ_PREFERENCE.to_owned(),
        "secondary".to_owned(),
    ));
    world.save(saved);
    let replica = routing::freeze_replica(&world);
    let mut it = open_ready(world, carts(), cx);
    it.open_price(1);
    it.type_in((1, &[0, 1, 0]), "250");
    it.store(|rows| rows[1] = vec![cart(2, 300)]);
    it.save();
    it.wait_until_saved();
    assert!(it.read(|view, _| view.conflict.is_some()));
    it.act(|view, args| view.resolve(Resolution::Mine, args));
    it.save();
    it.wait_until_saved();
    assert_eq!(it.rows()[1], [cart(2, 250)]);
    assert_eq!(it.rows(), it.stored());
    assert_eq!(replica.rows.lock().unwrap()[1], [cart(2, 200)]);
}
