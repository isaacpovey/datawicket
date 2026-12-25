mod odd;
pub mod shop;
mod speed;
mod table;

use std::time::{Duration, Instant};

use datawicket_core::catalog::{CompletionData, CompletionObject, ObjectKind, ObjectRef};

use super::*;
use crate::complete::{
    Insertion, Subject,
    card::{Card, Part},
};

/// The text without the cursor, and where the cursor was.
fn at_cursor(marked: &str) -> (String, usize) {
    let cursor = marked.find('‸').unwrap();
    (marked.replace('‸', ""), cursor)
}

fn complete_in(marked: &str, usage: &Usage) -> Vec<Suggestion> {
    let (text, cursor) = at_cursor(marked);
    let catalog = Catalog::new(shop::data());
    complete(CompleteRequest {
        text: &text,
        cursor,
        catalog: &catalog,
        usage,
    })
}

fn labels(marked: &str) -> Vec<String> {
    let suggestions = complete_in(marked, &Usage::default());
    suggestions.into_iter().map(|it| it.label).collect()
}

#[test]
fn the_first_suggestions_fit_the_place() {
    let wrong: Vec<_> = table::FIRST_SUGGESTIONS
        .iter()
        .filter_map(|(marked, expected)| {
            let found = labels(marked);
            let first = &found[..found.len().min(expected.len())];
            (first != *expected).then(|| format!("{marked}\n    {expected:?}\n    {first:?}"))
        })
        .collect();
    assert!(
        wrong.is_empty(),
        "{}\n{} wrong",
        wrong.join("\n"),
        wrong.len()
    );
}

/// Both only fit with their schemas, and then the shorter name still goes first.
#[test]
fn among_tables_of_other_schemas_the_shortest_name_goes_first() {
    let object = |name| CompletionObject {
        object: shop::table(name),
        fields: vec![],
        sampled_documents: None,
    };
    let catalog = Catalog::new(CompletionData {
        objects: ["sales.orders", "sales_long.a"].map(object).into(),
        ..CompletionData::default()
    });
    let text = "select * from sales";
    let found = complete(CompleteRequest {
        text,
        cursor: text.len(),
        catalog: &catalog,
        usage: &Usage::default(),
    });
    let labels: Vec<_> = found.iter().map(|it| &*it.label).collect();
    assert_eq!(labels, ["sales_long.a", "sales.orders"]);
}

#[test]
fn a_condition_is_completed_with_the_columns_of_its_table() {
    let of = |path: &[&str]| {
        condition_lead(&ObjectRef {
            kind: ObjectKind::Table,
            path: path.iter().map(|it| (*it).to_owned()).collect(),
        })
    };
    let lead = of(&["shop", "public", "orders"]).unwrap();
    assert_eq!(labels(&format!("{lead}st‸"))[..2], ["status", "store_id"]);
    let quoted = of(&["shop", "public", "Order Lines"]).unwrap();
    assert!(quoted.contains(r#"public."Order Lines""#));
}

#[test]
fn nothing_is_suggested_where_no_name_fits() {
    let wrong: Vec<_> = table::NOTHING
        .iter()
        .map(|marked| (marked, labels(marked)))
        .filter(|(_, found)| !found.is_empty())
        .collect();
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[test]
fn what_the_server_would_not_take_is_not_suggested() {
    for (marked, wrong) in table::WRONG {
        let found = labels(marked);
        let wrong: Vec<_> = found.iter().filter(|it| wrong.contains(&&***it)).collect();
        assert!(wrong.is_empty(), "{marked}\n    {wrong:?}");
    }
}

/// The text after the first suggestion is accepted, with the cursor in it.
fn accept(marked: &str) -> Option<String> {
    let (text, _) = at_cursor(marked);
    let first = complete_in(marked, &Usage::default()).into_iter().next()?;
    let Insertion {
        replaces,
        text: inserted,
        cursor,
    } = first.inserts;
    let (before, after) = inserted.split_at(cursor);
    let (start, end) = (&text[..replaces.start], &text[replaces.end..]);
    Some(format!("{start}{before}‸{after}{end}"))
}

#[test]
fn accepting_replaces_the_word_and_quotes_only_what_needs_it() {
    for (marked, expected) in table::ACCEPTED {
        assert_eq!(accept(marked).as_deref(), Some(*expected));
    }
}

#[test]
fn among_equals_the_one_that_needs_no_schema_goes_first() {
    let mut shop = shop::data();
    // Otherwise it would come first by its place in the database.
    shop.objects.reverse();
    let catalog = Catalog::new(shop);
    let text = "select * from orders";
    let found = complete(CompleteRequest {
        text,
        cursor: text.len(),
        catalog: &catalog,
        usage: &Usage::default(),
    });
    let first: Vec<_> = found.iter().take(2).map(|it| &*it.label).collect();
    assert_eq!(first, ["orders", "billing.orders"]);
}

#[test]
fn what_you_use_most_goes_first_among_equals() {
    let marked = "select s‸ from orders";
    assert_eq!(labels(marked)[0], "status");
    let mut usage = Usage::default();
    count_uses(
        "select settled_at from orders where SETTLED_AT > now()",
        &mut usage,
    );
    count_uses("select o.store_id from orders o", &mut usage);
    let first: Vec<_> = complete_in(marked, &usage)
        .into_iter()
        .map(|it| it.label)
        .take(3)
        .collect();
    assert_eq!(first, ["settled_at", "store_id", "status"]);
}

fn named(marked: &str) -> Option<(String, Subject)> {
    let (text, offset) = at_cursor(marked);
    let catalog = Catalog::new(shop::data());
    let found = named_at(NameRequest {
        text: &text,
        offset,
        catalog: &catalog,
    })?;
    Some((text[found.range].to_owned(), found.subject))
}

#[test]
fn a_name_in_the_text_is_found_in_the_catalog() {
    let table = |name: &str| Subject::Table(shop::table(name));
    let column = |name: &str, column: &str| Subject::Column {
        table: shop::table(name),
        name: column.to_owned(),
    };
    let orders = "public.orders";
    for (marked, expected) in [
        ("select * from ord‸ers", ("orders", table(orders))),
        (
            "select * from billing.or‸ders",
            ("orders", table("billing.orders")),
        ),
        (
            "select * from \"Order N‸otes\"",
            ("\"Order Notes\"", table("public.Order Notes")),
        ),
        (
            "select o.sta‸tus from orders o",
            ("status", column(orders, "status")),
        ),
        (
            "select STA‸TUS from orders o",
            ("STATUS", column(orders, "status")),
        ),
        ("select ‸o.status from orders o", ("o", table(orders))),
        ("select 1 from orders o‸", ("o", table(orders))),
        (
            "select t.sta‸tus from (select * from orders) t",
            ("status", column(orders, "status")),
        ),
        (
            "select low‸er(name) from stores",
            ("lower", Subject::Function("lower".to_owned())),
        ),
    ] {
        let (word, subject) = expected;
        assert_eq!(named(marked), Some((word.to_owned(), subject)), "{marked}");
    }
}

#[test]
fn what_is_not_in_the_catalog_has_no_name() {
    for marked in [
        "select * from ‸billing.orders",
        "with orders as (select 1 a) select * from ord‸ers",
        "select 'sta‸tus' from orders",
        "sel‸ect status from orders",
        "select * from inv‸oices",
        "select * from orders o where exists (select o.sta‸tus from stores o)",
    ] {
        assert_eq!(named(marked), None, "{marked}");
    }
}

#[test]
fn a_card_says_what_to_know_about_a_column() {
    let catalog = Catalog::new(shop::data());
    let detail = TableDetail::new(shop::orders_detail());
    let of = |name: &str, detail| {
        let subject = Subject::Column {
            table: shop::table("public.orders"),
            name: name.to_owned(),
        };
        card(&subject, (&catalog, detail)).unwrap()
    };
    let indexed = Part {
        words: "Not null, indexed by".to_owned(),
        code: "orders_status_placed_idx".to_owned(),
    };
    let labels = "pending, paid, shipped, settled, refunded, cancelled";
    assert_eq!(
        of("status", Some(&detail)),
        Card {
            title: "orders.status".to_owned(),
            kind: "order_status".to_owned(),
            parts: vec![indexed, Part::code(labels)],
        }
    );
    assert_eq!(
        of("status", None).parts,
        [Part::words("Not null"), Part::code(labels)]
    );
    assert_eq!(
        of("total", None).parts,
        [Part::words("Not null"), Part::words("With tax")]
    );
    assert_eq!(of("note", None).parts, [Part::words("Can be null")]);

    let orders = Subject::Table(shop::table("public.orders"));
    let orders = card(&orders, (&catalog, Some(&detail))).unwrap();
    assert_eq!(orders.parts[1], Part::words("What people bought"));
}

/// Each in the one before it, and none of them closed.
fn dollar_texts(count: usize) -> String {
    (0..count).map(|number| format!("$a{number}$ ")).collect()
}

#[test]
fn text_made_to_be_slow_is_not() {
    let started = Instant::now();
    let deep = 20_000;
    for marked in [
        format!("select {}‸", "(".repeat(deep)),
        format!("select * from {}‸", "(select * from ".repeat(deep)),
        format!("{}select ‸", "with a as (".repeat(deep)),
        format!("select {}‸", "$$ ".repeat(deep)),
        format!("select {}‸", dollar_texts(deep)),
        format!("select {}‸", "* ".repeat(5 * deep)),
        format!("with a as ({}‸", "\nselect 1".repeat(deep)),
        format!("with a as ({}", "\n\nselect 1".repeat(deep)).replacen("a as", "‸a as", 1),
        format!("select ‸ from {}", "orders, ".repeat(deep)),
        format!(
            "select ‸ from {}",
            "(select * from orders, orders) o, ".repeat(2_000)
        ),
        format!("select {}‸", "a.".repeat(deep)),
        format!("select {}‸", "'".repeat(deep)),
        format!("{}‸", "\nselect 1".repeat(deep)),
    ] {
        complete_in(&marked, &Usage::default());
    }
    assert!(started.elapsed() < Duration::from_secs(60));
}
