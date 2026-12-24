use datawicket_core::catalog::{Constraint, ObjectDetail, ObjectKind};

use super::{
    super::{
        content::{Answer, Content, Page},
        listing::*,
    },
    column, detail, field, orders, relation, table,
};
use crate::search_list::Step;

fn content(detail: &ObjectDetail) -> Content {
    let answer = Answer {
        detail: Some(detail.clone()),
        source: None,
    };
    Content::new(detail.object.kind, answer)
}

/// Every row in short, with a star at the selected one.
fn rows(listing: &Listing) -> Vec<String> {
    let detail = listing.content.detail().unwrap();
    let rows = listing.rows.iter().enumerate();
    rows.map(|(position, row)| {
        let name = match row {
            Row::Title(section) => format!("# {section:?}"),
            Row::Header(_) => "=".to_owned(),
            Row::Field(at) => detail.fields[*at].path.join("."),
            Row::Index(at) => listing.content.indexes()[*at].name.to_string(),
            Row::Nothing(_) => "nothing".to_owned(),
            Row::Space => String::new(),
        };
        let mark = if listing.position() == Some(position) {
            "*"
        } else {
            ""
        };
        format!("{name}{mark}")
    })
    .collect()
}

fn carts() -> ObjectDetail {
    let fields = [
        field("_id", &[("objectId", 1.)]),
        field("shipping", &[("object", 1.)]),
        field("shipping.country", &[("string", 1.)]),
        field("shipping.method", &[("string", 1.)]),
        field("total", &[("double", 1.)]),
    ];
    let mut carts = detail(table("carts"), fields.to_vec());
    carts.object.kind = ObjectKind::Collection;
    carts.sampled_documents = Some(1_000);
    carts
}

#[test]
fn a_table_lists_its_columns_and_then_its_indexes() {
    let listing = Listing::new(content(&orders()));
    assert_eq!(
        rows(&listing),
        [
            "# Columns",
            "=",
            "id",
            "customer_id",
            "store_id",
            "status",
            "note",
            "",
            "# Indexes",
            "=",
            "orders_pkey",
            "orders_note",
        ]
    );
}

#[test]
fn the_keyboard_only_stops_at_columns_and_indexes() {
    let mut listing = Listing::new(content(&orders()));
    let mut stops = Vec::new();
    for _ in 0..9 {
        listing.step(Step::Next);
        stops.extend(listing.position());
    }
    assert_eq!(stops, [2, 3, 4, 5, 6, 10, 11, 11, 11]);
    listing.select(Row::Title(Section::Columns));
    assert_eq!(listing.position(), Some(11));
    for _ in 0..9 {
        listing.step(Step::Previous);
    }
    assert_eq!(listing.position(), Some(2));
}

#[test]
fn words_are_looked_for_in_everything_on_the_page() {
    let constraint = |name: &str| Constraint {
        name: name.to_owned(),
        definition: "check (total >= 0)".to_owned(),
    };
    let mut listing = Listing::new(content(&ObjectDetail {
        constraints: vec![
            constraint("orders_total_check"),
            constraint("no_blank_note"),
        ],
        ..orders()
    }));
    listing.search("NOTE");
    let expected = [
        "# Columns",
        "=",
        "note",
        "",
        "# Indexes",
        "=",
        "orders_note",
    ];
    assert_eq!(rows(&listing), expected);
    assert_eq!(listing.constraints, [1]);
    assert_eq!(listing.diagram, None);

    listing.search("refunds");
    let linked = listing.diagram.as_ref().unwrap();
    assert_eq!(linked.boxes.len(), 2);
    assert_eq!(
        rows(&listing),
        ["# Columns", "nothing", "", "# Indexes", "nothing"]
    );
}

#[test]
fn a_table_that_is_left_out_of_the_diagram_is_found() {
    let many = (0..14).map(|at| relation(&format!("t{at}.order_id"), "orders.id"));
    let mut relations: Vec<_> = many.collect();
    relations[13].from.path[1] = "billing".to_owned();
    let last = relations[13].from.clone();
    let mut listing = Listing::new(content(&ObjectDetail {
        relations,
        ..orders()
    }));
    assert_eq!(listing.diagram.as_ref().unwrap().left_out, 2);
    for typed in ["t13", "billing", "billing.t13"] {
        listing.search(typed);
        let found = listing.diagram.as_ref().map(|it| &it.boxes[1..]);
        let found: Vec<_> = found.into_iter().flatten().map(|it| &it.object).collect();
        assert_eq!(found, [&last], "{typed}");
    }
}

#[test]
fn a_found_field_is_shown_with_the_ones_it_is_in() {
    let mut listing = Listing::new(content(&carts()));
    listing.search("country");
    assert_eq!(rows(&listing), ["shipping*", "shipping.country"]);
    listing.search("shipping");
    let all = ["shipping*", "shipping.country", "shipping.method"];
    assert_eq!(rows(&listing), all);
}

#[test]
fn a_selected_row_stays_selected_when_there_are_others_before_it() {
    let mut listing = Listing::new(content(&carts()));
    assert_eq!(rows(&listing)[0], "_id*");
    listing.select(Row::Field(3));
    let mut newer = carts();
    newer.fields.insert(1, field("coupon", &[("string", 1.)]));
    listing.replace(content(&newer));
    assert_eq!(rows(&listing)[4], "shipping.method*");

    let mut without_it = carts();
    without_it.fields.remove(3);
    without_it
        .fields
        .insert(1, field("coupon", &[("string", 1.)]));
    listing.replace(content(&without_it));
    assert_eq!(rows(&listing)[4], "total*");
}

#[test]
fn a_table_forgets_a_selected_column_that_is_gone() {
    let mut listing = Listing::new(content(&orders()));
    listing.select(Row::Field(1));
    assert_eq!(listing.points_to(), Some(&table("customers")));
    listing.replace(content(&detail(
        table("orders"),
        vec![column("id"), column("status")],
    )));
    assert_eq!(listing.selected(), None);
    assert_eq!(listing.points_to(), None);
}

#[test]
fn a_row_that_is_not_found_cannot_be_opened() {
    let mut listing = Listing::new(content(&orders()));
    listing.select(Row::Field(1));
    listing.search("status");
    assert_eq!(listing.points_to(), None);
    listing.search("");
    assert_eq!(listing.points_to(), None);
}

#[test]
fn pages_follow_from_what_the_server_gives() {
    let pages = |kind, detail| {
        let source = Some("select 1".to_owned());
        Content::new(kind, Answer { detail, source }).pages
    };
    let sampled = Some(carts());
    let declared = Some(orders());
    let withheld = Some(detail(table("carts"), vec![]));
    for (kind, detail, expected) in [
        (ObjectKind::Table, declared.clone(), vec![Page::Structure]),
        (
            ObjectKind::Collection,
            sampled.clone(),
            vec![Page::Schema, Page::Indexes],
        ),
        (
            ObjectKind::View,
            declared,
            vec![Page::Structure, Page::Definition],
        ),
        (
            ObjectKind::View,
            sampled,
            vec![Page::Schema, Page::Definition],
        ),
        (ObjectKind::View, withheld, vec![Page::Definition]),
        (ObjectKind::Function, None, vec![Page::Source]),
    ] {
        assert_eq!(pages(kind, detail), expected, "{kind:?}");
    }
}
