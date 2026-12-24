use std::{iter, sync::Arc, time::Instant};

use datawicket_core::{
    catalog::{ObjectKind, ObjectRef},
    connection::{ConnectionId, Environment, TabId},
};
use datawicket_store::{SavedField, SavedObject, SavedQueryId};
use datawicket_ui::{ConnectionFace, IconName, Logo};

use crate::palette::{
    names::Names,
    ranking::{AlsoIn, Candidate, Closeness, Fit, Kind, Wanted, fit, folded, matched},
    search::{Detail, Found, Item, Label, SearchedConnection, Sources, Target, search},
};

fn table(path: &[&str], columns: &[&str]) -> SavedObject {
    SavedObject {
        object: ObjectRef {
            kind: ObjectKind::Table,
            path: path.iter().map(|part| (*part).to_owned()).collect(),
        },
        fields: columns
            .iter()
            .map(|column| SavedField {
                path: column.split('.').map(str::to_owned).collect(),
                types: vec!["text".to_owned()],
            })
            .collect(),
    }
}

fn shop() -> Vec<SavedObject> {
    vec![
        table(&["shop", "public", "customers"], &["id", "last_order_at"]),
        table(&["shop", "public", "order_items"], &["order_id"]),
        table(
            &["shop", "public", "orders"],
            &["status", "shipping.country"],
        ),
        table(&["shop", "public", "reorders"], &[]),
    ]
}

fn connection(
    (name, environment): (&str, Environment),
    closeness: Closeness,
    names: Vec<SavedObject>,
) -> SearchedConnection {
    SearchedConnection {
        id: ConnectionId::generate(),
        face: ConnectionFace {
            logo: Logo::PostgreSql,
            name: name.to_owned().into(),
            environment,
        },
        closeness,
        names: Some(Arc::new(Names::new(names))),
    }
}

fn item(target: Target, name: &str, on: Option<&SearchedConnection>) -> Item {
    let (kind, words) = match target {
        Target::Tab(_) => (Kind::Tab, "tab"),
        Target::SavedQuery(_) => (Kind::SavedQuery, "saved"),
        Target::Run(_) | Target::Connection(_) | Target::Object(..) => (Kind::Run, "ran"),
    };
    let label = Label {
        icon: IconName::Terminal.into(),
        name: name.to_owned().into(),
        detail: Detail::words(words),
    };
    Item::new((target, kind), label, on.map(|it| it.id))
}

fn tab(name: &str, on: Option<&SearchedConnection>) -> Item {
    item(Target::Tab(TabId::generate()), name, on)
}

fn saved(name: &str, on: Option<&SearchedConnection>) -> Item {
    item(Target::SavedQuery(SavedQueryId::generate()), name, on)
}

fn line(Found { label, .. }: &Found) -> String {
    let words = label.detail.words.iter();
    let parts: Vec<_> = iter::once(&label.name).chain(words).cloned().collect();
    parts.join(" ")
}

fn lines(sources: &Sources, typed: &str) -> Vec<String> {
    search(sources, typed).iter().map(line).collect()
}

fn wanted(typed: &str) -> Vec<Wanted<'_>> {
    let words = typed.split(' ');
    let also_in = AlsoIn::Nowhere;
    words.map(|word| Wanted { word, also_in }).collect()
}

#[test]
fn a_name_fits_better_the_more_of_it_was_typed() {
    // The name starts after the last dot.
    for (typed, text, expected) in [
        ("orders", "public.orders", Some(Fit::Exact)),
        ("ORDERS", "public.Orders", Some(Fit::Exact)),
        ("public.orders", "public.orders", Some(Fit::Exact)),
        ("ord", "public.orders", Some(Fit::Prefix)),
        ("public.ord", "public.orders", Some(Fit::Prefix)),
        ("items", "public.order_items", Some(Fit::WordStart)),
        ("ders", "public.orders", Some(Fit::Inside)),
        ("ord", "public.reorders", Some(Fit::Inside)),
        ("order", "public.reorder_orders", Some(Fit::WordStart)),
        ("lic.ord", "public.orders", Some(Fit::Inside)),
        ("public", "public.orders", Some(Fit::Around)),
        ("ord status", "orders.status", Some(Fit::Exact)),
        ("status ord", "orders.status", Some(Fit::Exact)),
        ("orders country", "orders.status", None),
        ("ördé", "public.Ördérs", Some(Fit::Prefix)),
    ] {
        let (typed, text) = (folded(typed), folded(text));
        let candidate = Candidate {
            name: text.rfind('.').map_or(0, |dot| dot + 1),
            folded: &text,
        };
        assert_eq!(
            fit(&wanted(&typed), candidate),
            expected,
            "{typed} in {text}"
        );
    }
}

#[test]
fn folding_keeps_every_character_in_its_place() {
    for (text, expected) in [
        ("Late Orders", "late orders"),
        ("ÀÉ", "àé"),
        // Their lower case is longer or shorter.
        ("İstanbul 3 \u{212a}", "İstanbul 3 \u{212a}"),
    ] {
        assert_eq!(folded(text), expected);
        assert_eq!(folded(text).len(), text.len());
    }
}

#[test]
fn what_was_typed_is_pointed_out_once() {
    for (typed, name, expected) in [
        ("ord", "Late Orders by order", &[(5, 8)][..]),
        ("status ord", "orders.status", &[(0, 3), (7, 13)]),
        ("orders rder", "orders", &[(0, 6)]),
        ("ord ders", "orders", &[(0, 6)]),
        ("public", "orders", &[]),
    ] {
        let matched = matched(&wanted(typed), name).into_iter();
        let matched: Vec<_> = matched.map(|range| (range.start, range.end)).collect();
        assert_eq!(matched, expected, "{typed} in {name}");
    }
}

fn three_shops() -> Sources {
    let [dev, staging, production] = [
        (("shop-dev", Environment::Development), Closeness::Rest),
        (("shop-staging", Environment::Staging), Closeness::Recent(0)),
        (("shop-prod", Environment::Production), Closeness::Current),
    ]
    .map(|(about, closeness)| connection(about, closeness, shop()));
    let items = vec![
        saved("Late orders by carrier", None),
        tab("orders", Some(&dev)),
        tab("Revenue by country", Some(&production)),
    ];
    Sources {
        connections: vec![dev, staging, production],
        items,
        ..Sources::default()
    }
}

#[track_caller]
fn assert_first(sources: &Sources, typed: &str, expected: &[&str]) {
    let found = lines(sources, typed);
    let first = &found[..expected.len().min(found.len())];
    assert_eq!(first, expected, "{typed}");
}

#[test]
fn the_best_names_come_first_and_then_the_nearest() {
    let sources = three_shops();
    for (typed, expected) in [
        (
            "orders",
            &[
                "orders shop-prod",
                "orders shop-staging",
                "orders shop-dev",
                "orders tab on shop-dev",
                "Late orders by carrier saved",
                "reorders shop-prod",
            ][..],
        ),
        // A column is one step below a table that fits as well.
        (
            "order_i",
            &[
                "order_items shop-prod",
                "order_items shop-staging",
                "order_items shop-dev",
                "order_items.order_id column in shop-prod",
            ],
        ),
        ("country", &["Revenue by country tab on shop-prod"]),
        ("shop-p", &["shop-prod"]),
        ("nothing like this", &[]),
    ] {
        assert_first(&sources, typed, expected);
    }
}

#[test]
fn words_can_be_in_the_name_or_environment_of_the_connection() {
    let sources = three_shops();
    for (typed, expected) in [
        (
            "orders staging",
            &[
                "orders shop-staging",
                "reorders shop-staging",
                "orders.status column in shop-staging",
                "orders.shipping.country column in shop-staging",
            ][..],
        ),
        (
            "orders dev shop",
            &["orders shop-dev", "orders tab on shop-dev"],
        ),
        ("orders status dev", &["orders.status column in shop-dev"]),
        ("staging", &["shop-staging"]),
    ] {
        assert_first(&sources, typed, expected);
    }
}

#[test]
fn every_word_can_be_in_the_name_of_the_connection() {
    let sources = Sources {
        connections: vec![connection(
            ("orders production", Environment::Production),
            Closeness::Current,
            shop(),
        )],
        ..Sources::default()
    };
    for typed in ["orders production", "production orders", "orders orders"] {
        assert_eq!(
            lines(&sources, typed),
            [
                "orders orders production",
                "orders production",
                "reorders orders production",
                "orders.status column in orders production",
                "orders.shipping.country column in orders production",
            ],
            "{typed}"
        );
    }
}

#[test]
fn columns_do_not_come_along_with_their_table() {
    let sources = Sources {
        connections: vec![connection(
            ("shop", Environment::Development),
            Closeness::Current,
            shop(),
        )],
        items: vec![saved("reorder", None)],
        ..Sources::default()
    };
    assert_eq!(
        lines(&sources, "ord"),
        [
            "orders shop",
            "order_items shop",
            "order_items.order_id column in shop",
            "reorders shop",
            "customers.last_order_at column in shop",
            "reorder saved",
            "orders.status column in shop",
            "orders.shipping.country column in shop",
        ]
    );
}

#[test]
fn tables_that_share_a_name_say_where_they_are() {
    let sources = Sources {
        connections: vec![connection(
            ("shop", Environment::Development),
            Closeness::Current,
            vec![
                table(&["shop", "public", "orders"], &["id"]),
                table(&["shop", "archive", "orders"], &["id"]),
                table(&["shop", "archive", "carts"], &[]),
            ],
        )],
        items: vec![],
        ..Sources::default()
    };
    assert_eq!(
        lines(&sources, "archive"),
        [
            "carts shop",
            "archive.orders shop",
            "archive.orders.id column in shop",
        ]
    );
}

#[test]
fn the_same_name_says_which_connection_it_is_on() {
    let mut sources = three_shops();
    let [_, staging, production] = &sources.connections[..] else {
        panic!("not three shops");
    };
    let gone = connection(("gone", Environment::Staging), Closeness::Rest, vec![]);
    let name = "Refunds";
    sources.items = vec![
        saved(name, Some(production)),
        saved(name, Some(staging)),
        saved(name, Some(&gone)),
        tab(name, Some(staging)),
        tab(name, None),
    ];
    let details = |typed| {
        let found = search(&sources, typed).into_iter();
        let details = found.map(|it| (line(&it), it.label.detail.environment));
        details.collect::<Vec<_>>()
    };
    let (production, staging) = (Environment::Production, Environment::Staging);
    let expected = [
        ("Refunds tab", None),
        ("Refunds saved on shop-prod", Some(production)),
        ("Refunds tab on shop-staging", Some(staging)),
        ("Refunds saved on shop-staging", Some(staging)),
        ("Refunds saved", None),
    ]
    .map(|(line, environment)| (line.to_owned(), environment));
    assert_eq!(details("refunds"), expected);
    let [no_connection, _, on_staging, ..] = expected;
    assert_eq!(details("")[..2], [on_staging, no_connection]);
}

#[test]
fn nothing_typed_lists_the_tabs_and_the_connections() {
    let sources = Sources {
        connections: vec![
            connection(("a", Environment::Staging), Closeness::Rest, shop()),
            connection(("b", Environment::Staging), Closeness::Recent(1), shop()),
            connection(("c", Environment::Staging), Closeness::Current, shop()),
        ],
        items: vec![saved("saved", None), tab("tab", None)],
        ..Sources::default()
    };
    for typed in ["", "  "] {
        assert_eq!(lines(&sources, typed), ["tab tab", "c", "b", "a"]);
    }
}

/// Run it with `cargo test --release --config profile.release.debug-assertions=true -p datawicket
/// fifty_thousand -- --ignored --nocapture`. Without the assertions there are no test helpers.
#[test]
#[ignore = "only a release build is as fast as the budget asks"]
#[expect(clippy::print_stdout, reason = "the numbers are what it is for")]
fn fifty_thousand_objects_are_searched_within_a_frame() {
    let columns = [
        "id",
        "status",
        "created_at",
        "customer_id",
        "total",
        "currency",
    ];
    let things = ["orders", "customers", "events", "sessions", "invoices"];
    for columns in [&columns[..0], &columns] {
        let objects: Vec<_> = (0..50_000)
            .map(|number| {
                let name = format!("{}_{number}", things[number % things.len()]);
                table(&["shop", "public", &name], columns)
            })
            .collect();
        let sources = Sources {
            connections: vec![connection(
                ("shop", Environment::Production),
                Closeness::Current,
                objects,
            )],
            items: vec![],
            ..Sources::default()
        };
        for typed in ["o", "ord", "orders_49995", "s status", "public", "nowhere"] {
            let mut times: Vec<_> = (0..20)
                .map(|_| {
                    let started = Instant::now();
                    std::hint::black_box(search(&sources, typed));
                    started.elapsed()
                })
                .collect();
            times.sort();
            // The slowest says more about what else the machine was doing.
            let (median, slowest) = (times[10], times[19]);
            println!(
                "{} columns each, {typed:?}: {median:?}, slowest {slowest:?}",
                columns.len()
            );
            assert!(median.as_millis() < 16, "{typed}: {median:?}");
        }
    }
}
