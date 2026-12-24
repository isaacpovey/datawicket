use datawicket_access::{Effect, Levels};
use datawicket_core::{
    catalog::{CatalogObject, ObjectKind, ObjectRef},
    connection::{Connection, ConnectionId},
    engine::DatabaseChoice,
};

use crate::{
    broker::VisibleConnection,
    connections::tests::world::direct,
    mcp::names::{Choice, NotFound, closest, connections, find, labels, named_in, objects},
};

fn visible((folders, name): (&[&str], &str)) -> VisibleConnection {
    let connection = Connection {
        id: ConnectionId::generate(),
        name: name.to_owned(),
        ..direct()
    };
    VisibleConnection {
        folders: folders.iter().map(|&folder| folder.to_owned()).collect(),
        connection,
        levels: Levels {
            read: Effect::Allow,
            change: Effect::Ask,
            high: Effect::Deny,
        },
    }
}

fn shown<T>(choices: &[Choice<T>]) -> Vec<&str> {
    labels(choices).map(|(label, _)| label).collect()
}

#[test]
fn only_connections_that_share_a_name_are_shown_with_their_folder() {
    let choices = connections(vec![
        visible((&["Work", "EU"], "shop")),
        visible((&[], "shop")),
        visible((&["Work"], "activity")),
    ]);
    assert_eq!(shown(&choices), ["Work/EU/shop", "/shop", "activity"]);
}

#[test]
fn a_name_means_one_connection_or_none() {
    let all = connections(vec![
        visible((&["Work"], "shop")),
        visible((&[], "shop")),
        visible((&["Old"], "logs")),
        visible((&["Old"], "logs")),
        visible((&[], "activity")),
    ]);
    let several = |labels: [&str; 2]| Err(NotFound::Several(labels.map(str::to_owned).into()));
    let unknown = |closest: Option<&str>| {
        let closest = closest.map(str::to_owned);
        Err(NotFound::Unknown { closest })
    };
    for (wanted, expected) in [
        ("activity", Ok(4)),
        ("Work/shop", Ok(0)),
        ("/shop", Ok(1)),
        ("shop", several(["Work/shop", "/shop"])),
        ("Old/logs", several(["Old/logs", "Old/logs"])),
        ("activty", unknown(Some("activity"))),
        ("work/shop", unknown(Some("Work/shop"))),
        ("billing", unknown(None)),
        ("", unknown(None)),
    ] {
        let expected = expected.map(|index: usize| all[index].item.connection.id);
        let found = find((&all, wanted)).map(|one| one.item.connection.id);
        assert_eq!(found, expected, "{wanted}");
    }
}

fn object((kind, path): (ObjectKind, &[&str])) -> CatalogObject {
    CatalogObject {
        object: ObjectRef {
            kind,
            path: path.iter().map(|&part| part.to_owned()).collect(),
        },
        estimated_rows: None,
        size_bytes: None,
    }
}

#[test]
fn objects_are_named_as_a_query_names_them() {
    let postgres = vec![
        object((ObjectKind::Schema, &["shop", "public"])),
        object((ObjectKind::Table, &["shop", "public", "orders"])),
        object((ObjectKind::Function, &["shop", "public", "now()"])),
        object((ObjectKind::View, &["shop", "sales", "daily"])),
    ];
    let choices = objects((postgres, DatabaseChoice::OnePerConnection));
    assert_eq!(shown(&choices), ["public.orders", "sales.daily"]);
    assert!(find((&choices, "orders")).is_ok());
    assert!(find((&choices, "public.orders")).is_ok());

    let mongo = vec![object((ObjectKind::Collection, &["activity", "carts"]))];
    let choices = objects((mongo, DatabaseChoice::OnePerRun { default: "test" }));
    assert_eq!(shown(&choices), ["activity.carts"]);
}

#[test]
fn the_closest_name_is_one_that_could_have_been_meant() {
    let names = [
        ("public.orders", "orders"),
        ("public.order_lines", "order_lines"),
        ("public.customers", "customers"),
    ];
    let long = "o".repeat(1000);
    for (wanted, expected) in [
        ("ordrs", Some("public.orders")),
        ("ORDER_LINE", Some("public.order_lines")),
        ("public.custmers", Some("public.customers")),
        ("invoices", None),
        ("", None),
        (&long, None),
    ] {
        let found = closest((names.into_iter(), wanted));
        assert_eq!(found.as_deref(), expected, "{wanted}");
    }
    assert_eq!(closest(([(&*long, &*long)].into_iter(), "orders")), None);
}

#[test]
fn a_query_names_the_tables_whose_names_are_whole_words_in_it() {
    let tables = ["orders", "order_lines", "Customers", "lines"];
    let catalog = tables.map(|table| object((ObjectKind::Table, &["shop", "public", table])));
    let choices = objects((catalog.into(), DatabaseChoice::OnePerConnection));
    let query = "select nme from public.ORDERS join \"Customers\" using (order_lines_id)";
    let named = named_in((choices, query));
    assert_eq!(shown(&named), ["public.orders", "public.Customers"]);
}
