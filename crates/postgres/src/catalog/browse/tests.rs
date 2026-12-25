use std::num::NonZeroU32;

use datawicket_core::{
    browse::{BrowseRequest, Condition, FilterRequest, PageKey, Sort, Test},
    catalog::{ObjectKind, ObjectRef},
    value::Value,
};
use tokio_postgres::types::Type;

use super::{
    browse_source,
    filter::{Filter, MAX_FILTER_BYTES},
    filter_source,
    order::{Order, Place, Start, Table, TableColumn},
    statement::{PageRequest, PageStatement},
};
use crate::catalog::error::CatalogError;

fn filter(typed: &str) -> Result<String, CatalogError> {
    Filter::parse(typed).map(|filter| filter.sql)
}

#[test]
fn a_filter_is_written_again_from_its_tree() {
    for (typed, written) in [
        ("total > 500", "total > 500"),
        ("status = 'paid' -- only these", "status = 'paid'"),
        ("a /* ) */ = 1", "a = 1"),
        ("a = 1 or b = 2 and not c", "a = 1 OR (b = 2 AND NOT c)"),
        ("(a = 1 or b = 2) and c", "(a = 1 OR b = 2) AND c"),
        (r#""Order Id" = 1"#, r#""Order Id" = 1"#),
        (
            r#""x""; drop table orders; --" = '; --'"#,
            r#""x""; drop table orders; --" = '; --'"#,
        ),
        ("$$it's$$ = name", "'it''s' = name"),
        // Means the same whatever `standard_conforming_strings` is
        (r"path = 'C:\'' or true --'", r"path = E'C:\\'' or true --'"),
        ("id in (select 1)", "id IN (SELECT 1)"),
        ("true;", "true"),
    ] {
        assert_eq!(filter(typed).unwrap(), written, "{typed}");
    }
}

#[test]
fn a_filter_is_one_condition() {
    for typed in [
        "1=1; drop table x",
        "true; select 1",
        "1=1 union select 1",
        "1=1 order by 1",
        "1=1 limit 1",
        "1=1 offset 1",
        "1=1 for update",
        "1=1 group by a",
        "1=1 having true",
        "1=1 window w as ()",
        "id = $1",
        "id = $2",
    ] {
        let refused = filter(typed);
        assert!(
            matches!(refused, Err(CatalogError::NotOneCondition)),
            "{typed}: {refused:?}"
        );
    }
}

#[test]
fn a_filter_must_parse() {
    for typed in [
        "",
        "-- nothing",
        "1=1) union select 1 --",
        "1=1) union select (1",
        "(1=1",
        "1=1 /*",
        "a = 'open",
        "a = 1 b = 2",
        "1=1 fetch first 1 rows with ties",
        "drop table x",
        "a = 1\0",
    ] {
        let refused = filter(typed);
        assert!(
            matches!(refused, Err(CatalogError::FilterSyntax(_))),
            "{typed}: {refused:?}"
        );
    }
}

#[test]
fn a_filter_nested_too_deeply_is_refused() {
    let nested = format!("{}true", "not ".repeat(MAX_FILTER_BYTES / 5));
    assert!(matches!(
        filter(&nested),
        Err(CatalogError::FilterSyntax(_))
    ));
}

#[test]
fn a_filter_may_be_so_long() {
    let condition = |length: usize| format!("a = '{}'", "x".repeat(length - 6));
    assert!(filter(&condition(MAX_FILTER_BYTES)).is_ok());
    let refused = filter(&condition(MAX_FILTER_BYTES + 1));
    assert!(matches!(refused, Err(CatalogError::FilterTooLong)));
}

fn column(name: &str, type_oid: u32) -> TableColumn {
    TableColumn {
        name: name.to_owned(),
        type_oid,
        nullable: false,
        operators: Some("pg_catalog".to_owned()),
    }
}

/// `note` may be null, `kind` has no order, and `code` is sorted by an extension.
fn table() -> Table {
    Table {
        columns: vec![
            column("id", Type::INT8.oid()),
            TableColumn {
                nullable: true,
                ..column("note", Type::TEXT.oid())
            },
            TableColumn {
                operators: None,
                ..column("kind", Type::JSON.oid())
            },
            TableColumn {
                operators: Some("ext".to_owned()),
                ..column("code", 90_000)
            },
        ],
        key: vec!["id".to_owned()],
        place: Place::InTable,
    }
}

fn ascending(name: &str) -> Sort {
    Sort {
        path: vec![name.to_owned()],
        descending: false,
    }
}

fn descending(name: &str) -> Sort {
    Sort {
        descending: true,
        ..ascending(name)
    }
}

fn page(order: &Order, start: Option<Vec<Option<&str>>>) -> PageStatement {
    let start = start.map(|texts| {
        let texts = texts.into_iter().map(|text| text.map(str::to_owned));
        Start(texts.collect())
    });
    PageRequest {
        schema: "public",
        table: "t",
        columns: vec!["id"],
        order,
        filter: None,
        start: start.as_ref(),
        limit: NonZeroU32::new(200).unwrap(),
    }
    .statement()
}

#[test]
fn the_first_page_is_ordered_by_what_tells_rows_apart() {
    let keyless = |place| Table {
        key: vec![],
        place,
        ..table()
    };
    for (table, sort, sql) in [
        (
            table(),
            None,
            r#"select "id", "id" from "public"."t" order by 2 desc limit 201"#,
        ),
        (
            table(),
            Some(ascending("note")),
            r#"select "id", "note", "id" from "public"."t" order by 2 asc, 3 asc limit 201"#,
        ),
        (
            table(),
            Some(ascending("id")),
            r#"select "id", "id" from "public"."t" order by 2 asc limit 201"#,
        ),
        (
            keyless(Place::InTable),
            None,
            r#"select "id", "ctid" from "public"."t" order by 2 asc limit 201"#,
        ),
        (
            keyless(Place::InTableAndPart),
            Some(descending("note")),
            r#"select "id", "note", "tableoid", "ctid" from "public"."t" order by 2 desc, 3 desc, 4 desc limit 201"#,
        ),
        (
            keyless(Place::Nowhere),
            None,
            r#"select "id" from "public"."t" limit 201"#,
        ),
    ] {
        let order = table.order(sort.as_ref()).unwrap();
        assert_eq!(page(&order, None).sql, sql);
    }
}

/// The conditions of a later page, one for each part of the table.
fn places(statement: &PageStatement) -> Vec<&str> {
    let parts = statement.sql.split(") union all (");
    parts
        .map(|part| part.split_once(" where ").unwrap().1)
        .map(|part| part.split_once(" order by ").unwrap().0)
        .collect()
}

#[test]
fn each_part_of_the_table_is_read_in_order_and_no_further_than_needed() {
    let order = table().order(Some(&ascending("note"))).unwrap();
    let statement = page(&order, Some(vec![Some("a"), Some("7")]));
    let ending = "order by 2 asc, 3 asc limit 201";
    let select = r#"select "id", "note", "id" from "public"."t" where"#;
    assert_eq!(
        statement.sql,
        format!(
            r#"({select} (("note", "id") operator("pg_catalog".>) ($1, $2)) {ending}) union all ({select} ("note" is null) {ending}) {ending}"#
        )
    );
}

/// The parts after `start`, and the values that say where that is.
fn after(sort: Option<&Sort>, start: Vec<Option<&str>>) -> (Vec<String>, Vec<String>) {
    let order = table().order(sort).unwrap();
    let statement = page(&order, Some(start));
    let parts = places(&statement).into_iter().map(str::to_owned).collect();
    let values = statement.parameters.into_iter().map(|value| value.text);
    (parts, values.collect())
}

#[test]
fn a_later_page_starts_after_the_last_row() {
    let (parts, values) = after(None, vec![Some("7")]);
    assert_eq!(parts, [r#"(("id") operator("pg_catalog".<) ($1))"#]);
    assert_eq!(values, ["7"]);

    let (parts, values) = after(Some(&descending("note")), vec![Some("'; --"), Some("7")]);
    assert_eq!(
        parts,
        [r#"(("note", "id") operator("pg_catalog".<) ($1, $2))"#]
    );
    assert_eq!(values, ["'; --", "7"]);
}

#[test]
fn nulls_are_the_largest_values() {
    let value = || vec![Some("a"), Some("7")];
    let null = || vec![None, Some("7")];
    let larger = r#"(("note", "id") operator("pg_catalog".>) ($1, $2))"#;
    let later_nulls = r#"("note" is null and ("id") operator("pg_catalog".>) ($1))"#;
    let earlier_nulls = r#"("note" is null and ("id") operator("pg_catalog".<) ($1))"#;

    let (parts, _) = after(Some(&ascending("note")), value());
    assert_eq!(parts, [larger, r#"("note" is null)"#]);
    let (parts, values) = after(Some(&ascending("note")), null());
    assert_eq!(parts, [later_nulls]);
    assert_eq!(values, ["7"]);
    let (parts, _) = after(Some(&descending("note")), null());
    assert_eq!(parts, [earlier_nulls, r#"("note" is not null)"#]);
}

#[test]
fn operators_come_from_the_schema_that_sorts_the_type() {
    let (parts, _) = after(Some(&ascending("code")), vec![Some("a"), Some("7")]);
    assert_eq!(
        parts,
        [concat!(
            r#"(("code") operator("ext".>=) ($1) and (("code") operator("ext".>) ($1)"#,
            r#" or ("id") operator("pg_catalog".>) ($2)))"#
        )]
    );
}

#[test]
fn a_filter_stays_inside_its_brackets() {
    let order = table().order(None).unwrap();
    let filter = Filter::parse("a or b").unwrap();
    let start = Start(vec![Some("7".to_owned())]);
    let statement = PageRequest {
        schema: r#"s"."t"#,
        table: r#"x"; drop table y; --"#,
        columns: vec![r#"größe", ""#],
        order: &order,
        filter: Some(&filter),
        start: Some(&start),
        limit: NonZeroU32::MIN,
    }
    .statement();
    assert_eq!(
        statement.sql,
        concat!(
            r#"select "größe"", """, "id" from "s"".""t"."x""; drop table y; --""#,
            r#" where (a OR b) and (("id") operator("pg_catalog".<) ($1))"#,
            " order by 2 desc limit 2"
        )
    );
}

#[test]
fn sorts_by_a_column_that_has_an_order() {
    for sort in [
        ascending("missing"),
        ascending("kind"),
        ascending("ctid"),
        Sort {
            path: vec!["note".to_owned(), "id".to_owned()],
            descending: false,
        },
    ] {
        let refused = table().order(Some(&sort));
        assert!(matches!(refused, Err(CatalogError::NotSortable)));
    }
}

#[test]
fn a_page_says_what_it_is_sorted_by_at_first() {
    assert_eq!(table().order_at_first(), Some(descending("id")));
}

#[test]
fn a_key_that_may_not_be_read_or_ordered_is_not_used() {
    for key in ["missing", "kind"] {
        let table = Table {
            key: vec![key.to_owned()],
            ..table()
        };
        let names = table.order(None).unwrap().terms;
        assert_eq!(names[0].name, "ctid");
        assert_eq!(table.order_at_first(), None);
    }
}

#[test]
fn a_page_key_must_fit_the_order() {
    let order = table().order(Some(&ascending("note"))).unwrap();
    let start = |values| Start::parse(&order, &PageKey(values));

    let texts = start(vec![text("a"), text("7")]).unwrap();
    assert_eq!(texts, Start(vec![Some("a".into()), Some("7".into())]));
    let texts = start(vec![Value::Null, text("7")]).unwrap();
    assert_eq!(texts, Start(vec![None, Some("7".into())]));

    for wrong in [
        vec![],
        vec![text("a")],
        vec![text("a"), text("7"), text("8")],
        vec![text("a"), Value::Null],
        vec![text("a"), Value::Bool(true)],
    ] {
        assert!(matches!(start(wrong), Err(CatalogError::WrongPageKey)));
    }
}

#[test]
fn nothing_follows_the_first_page_without_a_way_to_tell_rows_apart() {
    let view = Table {
        key: vec![],
        place: Place::Nowhere,
        ..table()
    };
    let order = view.order(None).unwrap();
    let next = Start::parse(&order, &PageKey(vec![]));
    assert!(matches!(next, Err(CatalogError::NothingToPageBy)));
}

#[test]
fn the_source_of_a_page_can_be_read_and_run() {
    let request = BrowseRequest {
        object: ObjectRef {
            kind: ObjectKind::Table,
            path: ["shop", "public", "Order Lines"].map(str::to_owned).into(),
        },
        filter: None,
        sort: None,
        after: None,
        limit: NonZeroU32::new(200).unwrap(),
    };
    assert_eq!(
        browse_source(&request).unwrap(),
        "select *\nfrom \"public\".\"Order Lines\"\nlimit 200"
    );
    let filtered = BrowseRequest {
        filter: Some("total>500 -- big".to_owned()),
        sort: Some(descending("placed_at")),
        ..request.clone()
    };
    assert_eq!(
        browse_source(&filtered).unwrap(),
        "select *\nfrom \"public\".\"Order Lines\"\nwhere total > 500\norder by \"placed_at\" desc\nlimit 200"
    );
    let refused = browse_source(&BrowseRequest {
        filter: Some("1=1; drop table x".to_owned()),
        ..request
    });
    assert!(matches!(refused, Err(CatalogError::NotOneCondition)));
}

fn text(text: &str) -> Value {
    Value::Text(text.to_owned())
}

fn on(path: &[&str], test: Test) -> Condition {
    let path = path.iter().map(|name| (*name).to_owned()).collect();
    Condition { path, test }
}

fn within(typed: Option<&str>, conditions: Vec<Condition>) -> Result<String, CatalogError> {
    let within = typed.map(str::to_owned);
    filter_source(&FilterRequest { within, conditions })
}

#[test]
fn a_cell_becomes_a_condition() {
    let is = |name: &str, value| vec![on(&[name], Test::Is(value))];
    let is_not = |name: &str, value| vec![on(&[name], Test::IsNot(value))];
    let paid = || is("status", text("paid"));
    for (typed, conditions, written) in [
        (None, paid(), "status = 'paid'"),
        (
            None,
            [is_not("Order Id", Value::Int64(7)), paid()].concat(),
            r#""Order Id" IS DISTINCT FROM '7' AND status = 'paid'"#,
        ),
        (
            Some("a = 1 or b -- x"),
            paid(),
            "(a = 1 OR b) AND status = 'paid'",
        ),
        (
            Some("a and b"),
            is("c", Value::Null),
            "a AND b AND c IS NOT DISTINCT FROM NULL",
        ),
        (None, is_not("c", Value::Null), "c IS DISTINCT FROM NULL"),
        (
            None,
            is("x; --", text("' or true --")),
            r#""x; --" = ''' or true --'"#,
        ),
        (
            None,
            is("meta", Value::Json("{}".to_owned())),
            "meta::text = '{}'",
        ),
    ] {
        let source = within(typed, conditions).unwrap();
        assert_eq!(source, written);
        assert_eq!(filter(&source).unwrap(), written);
    }
}

#[test]
fn what_no_condition_can_say_is_refused() {
    let paid = || on(&["status"], Test::Is(text("paid")));
    let long = "x".repeat(MAX_FILTER_BYTES - 5);
    for (typed, conditions) in [
        (None, vec![]),
        (Some("a = 1"), vec![]),
        (Some("a = 1; drop table x"), vec![paid()]),
        (Some("a = 1) or (true"), vec![paid()]),
        (None, vec![on(&[], Test::Is(Value::Null))]),
        (None, vec![on(&["meta", "a"], Test::Is(Value::Null))]),
        (None, vec![on(&["a"], Test::HasType(vec!["string".into()]))]),
        (None, vec![on(&["a"], Test::Is(Value::ObjectId([0; 12])))]),
        (None, vec![on(&["a"], Test::Is(text("a\0b")))]),
        (None, vec![on(&["a"], Test::Is(text(&long)))]),
    ] {
        let asked = format!("{typed:?} {conditions:?}");
        assert!(within(typed, conditions).is_err(), "{asked:.200}");
    }
}
