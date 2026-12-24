use std::{
    fmt::Write,
    time::{Duration, Instant},
};

use datawicket_core::catalog::{CompletionData, CompletionObject, Relation, RelationSource};

use super::{super::*, shop};

const TABLES: usize = 5_000;
const LINES: usize = 2_000;

/// The budget is 50 ms in an optimised build. This is far more than it takes without optimisation,
/// so that only work that grows faster than the text or the database fails on a slow machine.
const ALLOWED: Duration = Duration::from_millis(500);
/// Something else may keep the machine busy during one of them.
const ATTEMPTS: usize = 3;

/// The columns of `orders` in every table, and a foreign key from each to the one before.
fn large_catalog() -> Catalog {
    let shop = shop::data();
    let orders = shop::table("public.orders");
    let orders = shop.objects.iter().find(|it| it.object == orders).unwrap();
    let table = |number: usize| shop::table(&format!("public.orders_{number}"));
    Catalog::new(CompletionData {
        objects: (0..TABLES)
            .map(|number| CompletionObject {
                object: table(number),
                fields: orders.fields.clone(),
                sampled_documents: None,
            })
            .collect(),
        relations: (1..TABLES)
            .map(|number| Relation {
                name: format!("orders_{number}_fkey"),
                source: RelationSource::Declared,
                from: table(number),
                from_fields: vec!["customer_id".to_owned()],
                to: table(number - 1),
                to_fields: vec!["id".to_owned()],
            })
            .collect(),
        ..shop
    })
}

/// Many short statements, then one that takes up the other half of the file.
fn long_file() -> String {
    let mut file = String::new();
    for line in 0..LINES / 2 {
        writeln!(
            file,
            "select o.id, o.status from orders_{line} o where o.total > {line}; -- {line}"
        )
        .unwrap();
    }
    file.push_str("select 1\n");
    for line in 1..LINES / 2 - 1 {
        writeln!(
            file,
            "  , (select max(total) from orders_{line} where id = {line})"
        )
        .unwrap();
    }
    file
}

#[test]
fn suggestions_come_in_time_for_a_large_database_and_a_long_file() {
    let catalog = large_catalog();
    let file = long_file();
    let usage = Usage::default();
    for typed in [
        "from orders_7 o where o.st",
        "from ord",
        "from orders_7 o join orders_8 p on ",
        "from orders_7 o where s",
    ] {
        let text = format!("{file}{typed}");
        let request = CompleteRequest {
            text: &text,
            cursor: text.len(),
            catalog: &catalog,
            usage: &usage,
        };
        assert!(!complete(request).is_empty());
        let time = || {
            let started = Instant::now();
            complete(request);
            started.elapsed()
        };
        let took = std::iter::repeat_with(time).take(ATTEMPTS).min().unwrap();
        assert!(took < ALLOWED, "{took:?} for {typed}");
    }
}
