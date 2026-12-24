use std::sync::Arc;

use datawicket_core::{
    catalog::{Index, ObjectDetail, ObjectKind, ObjectRef},
    engine::{EngineError, Session},
};
use tokio_postgres::Client;

use super::shop::{Shop, object, table};
use crate::integration::{on_each_version, server::Server};

on_each_version!(
    runs_on_an_empty_database,
    says_what_it_leaves_out,
    says_it_leaves_out_replica_identity,
    what_has_no_definition,
);

const COPY: &str = "copy";
/// What the definitions say they need, and an extension's index.
const NEEDED: &str = r#"
create extension pg_trgm;
create schema billing;
create schema "Odd ""Names"".";
create domain billing.percentage as numeric(5,2) not null check (value between 0 and 100);
create sequence billing.invoice_numbers;
"#;

/// The same object in the other database.
fn copied(object: &ObjectRef) -> ObjectRef {
    let mut copied = object.clone();
    copied.path[0] = COPY.to_owned();
    copied
}

async fn definition(session: &Arc<dyn Session>, object: &ObjectRef) -> String {
    session.definition(object).await.unwrap().unwrap()
}

/// Without knowing what depends on what: goes round until nothing more can be created.
async fn create_all(database: &Client, mut sources: Vec<String>) {
    while !sources.is_empty() {
        let mut refused = vec![];
        for source in &sources {
            if let Err(error) = database.batch_execute(source).await {
                refused.push((source.clone(), error));
            }
        }
        assert!(refused.len() < sources.len(), "{refused:#?}");
        sources = refused.into_iter().map(|(source, _)| source).collect();
    }
}

fn is_described(object: &ObjectRef) -> bool {
    matches!(
        object.kind,
        ObjectKind::Table | ObjectKind::View | ObjectKind::MaterializedView
    )
}

/// Sizes and scans say nothing about what the object is.
fn unmeasured(detail: ObjectDetail) -> ObjectDetail {
    let unmeasured = |index| Index {
        size_bytes: None,
        scans: None,
        ..index
    };
    let indexes = detail.indexes;
    ObjectDetail {
        estimated_rows: None,
        size_bytes: None,
        indexes: indexes.map(|it| it.into_iter().map(unmeasured).collect()),
        ..detail
    }
}

fn in_copy(detail: ObjectDetail) -> ObjectDetail {
    let relations = detail.relations.into_iter().map(|relation| {
        let (from, to) = (copied(&relation.from), copied(&relation.to));
        datawicket_core::catalog::Relation {
            from,
            to,
            ..relation
        }
    });
    ObjectDetail {
        object: copied(&detail.object),
        relations: relations.collect(),
        ..detail
    }
}

fn without_notes(definition: &str) -> String {
    let source = |line: &&str| !line.starts_with("-- Does not include");
    definition.lines().filter(source).collect()
}

async fn runs_on_an_empty_database(server: Server) {
    let shop = Shop::seed(server).await;
    let listed = shop.session.catalog().await.unwrap();
    let from_an_extension =
        "select pg_catalog.concat(proname, '(', pg_get_function_identity_arguments(oid), ')')
        from pg_proc where oid in (select objid from pg_depend where deptype = 'e')";
    let extension = shop.admin.query(from_an_extension, &[]).await.unwrap();
    let extension: Vec<String> = extension.iter().map(|row| row.get(0)).collect();
    let partitions = ["visits_2025", "visits_2026"].map(|name| table("public", name));
    let objects: Vec<_> = listed
        .into_iter()
        .map(|listed| listed.object)
        .chain(partitions)
        .filter(|object| object.kind != ObjectKind::Schema)
        .filter(|object| !extension.contains(&object.path[2]) && object.path[2] != "longest(text)")
        .collect();
    assert_eq!(objects.len(), 31);
    let mut definitions = vec![];
    for object in &objects {
        definitions.push(definition(&shop.session, object).await);
    }

    let create = format!("create database {COPY}");
    shop.admin.batch_execute(&create).await.unwrap();
    let (database, copy) = shop.open_database(COPY).await;
    database.batch_execute(NEEDED).await.unwrap();
    create_all(&database, definitions.clone()).await;

    for (object, original) in objects.iter().zip(&definitions) {
        let again = definition(&copy, &copied(object)).await;
        assert_eq!(without_notes(&again), without_notes(original));
        if is_described(object) {
            let original = shop.session.describe(object).await.unwrap();
            let again = copy.describe(&copied(object)).await.unwrap();
            assert_eq!(unmeasured(again), in_copy(unmeasured(original)));
        }
    }
}

fn notes(definition: &str) -> Vec<&str> {
    let notes = definition.lines().take_while(|line| line.starts_with("--"));
    notes.collect()
}

async fn says_what_it_leaves_out(server: Server) {
    let shop = Shop::seed(server).await;
    let hostile = r#"
        create table "a
drop table orders; --" (id int);
        create view uses_it as select * from "a
drop table orders; --""#;
    shop.admin.batch_execute(hostile).await.unwrap();
    for (object, expected) in [
        (
            table("public", "people"),
            vec![
                "-- Does not include: owner and privileges, trigger stamp_people, row level security, policy adults",
            ],
        ),
        (
            table("public", "visits"),
            vec![
                "-- Does not include: owner and privileges, 2 partitions",
                "-- Needs: table public.stores",
            ],
        ),
        (
            table("billing", "orders"),
            vec![
                "-- Does not include: owner and privileges",
                "-- Needs: function billing.next_reference(), schema billing, type billing.order_status, type billing.percentage",
            ],
        ),
        (
            object(ObjectKind::View, "public", "uses_it"),
            vec![
                "-- Does not include: owner and privileges",
                r#"-- Needs: table public."a drop table orders; --""#,
            ],
        ),
    ] {
        let definition = definition(&shop.session, &object).await;
        assert_eq!(notes(&definition), expected, "{definition}");
    }
}

async fn says_it_leaves_out_replica_identity(server: Server) {
    let shop = Shop::seed(server).await;
    let without = "
        create table logs (id int);
        alter table logs replica identity nothing;
        create table events (id int) partition by list (id);
        alter table events replica identity nothing";
    shop.admin.batch_execute(without).await.unwrap();
    for name in ["logs", "events"] {
        let definition = definition(&shop.session, &table("public", name)).await;
        let expected = "-- Does not include: owner and privileges, replica identity";
        assert_eq!(notes(&definition), [expected], "{definition}");
    }
}

async fn what_has_no_definition(server: Server) {
    let shop = Shop::seed(server).await;
    for object in [
        object(ObjectKind::Function, "public", "longest(text)"),
        ObjectRef {
            kind: ObjectKind::Schema,
            path: vec!["shop".to_owned(), "billing".to_owned()],
        },
    ] {
        assert_eq!(shop.session.definition(&object).await.unwrap(), None);
    }
    let missing = shop.session.definition(&table("public", "missing")).await;
    assert!(
        matches!(&missing, Err(EngineError::Query { code: Some(code), .. }) if code == "42P01"),
        "{missing:?}"
    );
}
