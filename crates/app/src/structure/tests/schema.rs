use datawicket_core::{
    browse::{Condition, Test},
    catalog::{Field, Index, IndexKey, MixedTypes, ObjectDetail, ObjectKind, ObjectRef, PathKind},
    value::Value,
};

use super::{super::schema::*, detail, field, index};

fn collection(fields: Vec<Field>) -> ObjectDetail {
    let object = ObjectRef {
        kind: ObjectKind::Collection,
        path: ["activity", "carts"].map(str::to_owned).to_vec(),
    };
    ObjectDetail {
        sampled_documents: Some(1_000),
        ..detail(object, fields)
    }
}

#[test]
fn one_type_needs_no_share() {
    let types = |types: &[(&str, f64)]| {
        let fields = collection(vec![field("total", types)]);
        schema_fields(&fields)[0].types.to_string()
    };
    assert_eq!(types(&[("double", 1.)]), "double");
    let several = types(&[("double", 0.965), ("string", 0.031), ("null", 0.004)]);
    assert_eq!(several, "double 96%, string 3%, null <1%");
}

/// 3% of documents have a string where the others have a number.
fn mixed(path: &[&str]) -> Field {
    Field {
        path: path.iter().map(|it| (*it).to_owned()).collect(),
        mixed: Some(MixedTypes {
            usual: "number".to_owned(),
            others: vec!["string".to_owned()],
            missed: 0.03,
        }),
        examples: vec![Value::Text("n/a".to_owned()), Value::Double(2184.5)],
        ..field("", &[("double", 0.97), ("string", 0.03)])
    }
}

fn warning(field: Field) -> Warning {
    let fields = schema_fields(&collection(vec![field]));
    fields[0].warning.clone().unwrap()
}

#[test]
fn a_warning_shows_a_search_that_misses_documents() {
    let condition = |path: &[&str]| {
        let warning = warning(mixed(path));
        warning.message[warning.condition].to_owned()
    };
    assert_eq!(condition(&["total"]), "{ total: { $gt: 2184.5 } }");
    for (path, name) in [
        (&["order", "total"][..], "order.total"),
        (&["1st"], "1st"),
        (&["grand total"], "grand total"),
    ] {
        assert_eq!(
            condition(path),
            format!("{{ \"{name}\": {{ $gt: 2184.5 }} }}")
        );
    }
    // A query with these names would look in other fields.
    let long = "a".repeat(301);
    for path in [
        &["order.total"][..],
        &["$total"],
        &["a", "b.c"],
        &["a", ""],
        &[&long],
    ] {
        assert_eq!(condition(path), "");
    }
}

#[test]
fn a_query_cannot_name_what_stands_for_many_names() {
    let has_example = |path: &[&str], path_kind| {
        let field = Field {
            path_kind,
            ..mixed(path)
        };
        !warning(field).condition.is_empty()
    };
    assert!(!has_example(&["by_id", "*"], PathKind::MergedNames));
    assert!(!has_example(
        &["by_id", "*", "total"],
        PathKind::MergedNames
    ));
    assert!(has_example(&["by_id", "*"], PathKind::OneField));
}

#[test]
fn a_warning_knows_which_types_are_missed() {
    let missed = Condition {
        path: vec!["order".to_owned(), "total".to_owned()],
        test: Test::HasType(vec!["string".to_owned(), "symbol".to_owned()]),
    };
    assert_eq!(warning(mixed(&["order", "total"])).missed, Some(missed));
    // No query can name these.
    assert_eq!(warning(mixed(&["$total"])).missed, None);
    let merged = Field {
        path_kind: PathKind::MergedNames,
        ..mixed(&["by_id", "*"])
    };
    assert_eq!(warning(merged).missed, None);
    let clean = collection(vec![field("total", &[("double", 0.5), ("int", 0.5)])]);
    assert_eq!(schema_fields(&clean)[0].warning, None);
}

fn covered(indexes: &[Index], path: &[&str]) -> Coverage {
    let mut found = field("", &[("int", 1.)]);
    found.path = path.iter().map(|it| (*it).to_owned()).collect();
    let detail = ObjectDetail {
        indexes: Some(indexes.to_vec()),
        ..collection(vec![found])
    };
    schema_fields(&detail).remove(0).coverage
}

fn needs(fields: &[&str]) -> Way {
    Way {
        fields: fields.iter().map(|it| (*it).to_owned()).collect(),
        ..Way::default()
    }
}

fn after(ways: &[&[&str]]) -> Coverage {
    Coverage::With(ways.iter().map(|fields| needs(fields)).collect())
}

fn for_words(fields: &[&str]) -> Way {
    Way {
        for_words: true,
        ..needs(fields)
    }
}

fn on(name: &str, keys: Vec<IndexKey>) -> Index {
    Index {
        keys,
        ..index(name, &[])
    }
}

#[test]
fn the_first_field_of_an_index_can_be_searched_on_its_own() {
    let indexes = [
        index("a", &["status", "updatedAt", "shipping.country"]),
        index("b", &["userId", "shipping.country"]),
        index("c", &["status", "updatedAt", "total"]),
        index("d", &["status", "total"]),
    ];
    for (path, expected) in [
        (&["status"][..], Coverage::First),
        (&["userId"], Coverage::First),
        (&["updatedAt"], after(&[&["status"]])),
        (
            &["shipping", "country"],
            after(&[&["userId"], &["status", "updatedAt"]]),
        ),
        // Whoever names the first two names the first one.
        (&["total"], after(&[&["status"]])),
        (&["shipping"], Coverage::No),
        (&["coupon"], Coverage::No),
        // Another field than the one that is indexed.
        (&["shipping.country"], Coverage::No),
    ] {
        assert_eq!(covered(&indexes, path), expected, "{path:?}");
    }
    let total = IndexKey::Field("total".to_owned());
    let by_expression = on("e", vec![IndexKey::Expression, total]);
    assert_eq!(covered(&[by_expression], &["total"]), Coverage::No);
}

#[test]
fn an_index_that_is_not_used_does_not_count() {
    let hidden = Index {
        usable: false,
        ..index("a", &["total"])
    };
    assert_eq!(covered(&[hidden], &["total"]), Coverage::No);
    let not_told = ObjectDetail {
        indexes: None,
        ..collection(vec![field("total", &[("int", 1.)])])
    };
    assert_eq!(schema_fields(&not_told)[0].coverage, Coverage::NotKnown);
    let odd = ObjectDetail {
        fields: vec![mixed(&["order.total"])],
        ..not_told
    };
    assert_eq!(schema_fields(&odd)[0].coverage, Coverage::No);
}

#[test]
fn a_wildcard_leaves_out_what_it_was_told_to() {
    let names = |names: &[&str]| names.iter().map(|it| (*it).to_owned()).collect();
    let wildcard = |only: &[&str], except: &[&str]| {
        let (only, except) = (names(only), names(except));
        [on("all", vec![IndexKey::Wildcard { only, except }])]
    };
    let has = |index: &[Index], path: &[&str]| covered(index, path) == Coverage::First;
    let all = wildcard(&[], &[]);
    assert!(has(&all, &["total"]) && has(&all, &["shipping", "country"]));
    assert!(!has(&all, &["shipping.country"]));

    let some = wildcard(&["shipping"], &[]);
    assert!(has(&some, &["shipping"]) && has(&some, &["shipping", "country"]));
    assert!(!has(&some, &["total"]) && !has(&some, &["shippingDate"]));

    let others = wildcard(&[], &["shipping.country"]);
    assert!(has(&others, &["shipping"]) && has(&others, &["shipping", "method"]));
    assert!(!has(&others, &["shipping", "country"]));
    assert!(!has(&others, &["shipping", "country", "code"]));
}

#[test]
fn a_partial_index_needs_its_filter() {
    let partial = |index| Index {
        partial: true,
        ..index
    };
    let filtered = |way| Way {
        partial: true,
        ..way
    };
    let email = partial(index("a", &["email", "total"]));
    let covered = |indexes: &[Index], name| covered(indexes, &[name]);
    let one = std::slice::from_ref(&email);
    let only = Coverage::With(vec![filtered(needs(&[]))]);
    assert_eq!(covered(one, "email"), only);
    let both = Coverage::With(vec![filtered(needs(&["email"]))]);
    assert_eq!(covered(one, "total"), both);

    let all = index("b", &["email"]);
    assert_eq!(covered(&[email.clone(), all], "email"), Coverage::First);
    // Neither of these does for the other.
    let after_status = index("c", &["status", "email"]);
    let either = Coverage::With(vec![filtered(needs(&[])), needs(&["status"])]);
    assert_eq!(covered(&[after_status, email], "email"), either);
}

#[test]
fn a_text_index_only_finds_words() {
    let field = |name: &str| IndexKey::Field(name.to_owned());
    let words = IndexKey::Text(vec!["subject".to_owned()]);
    let text = [on("text", vec![field("status"), words, field("total")])];
    // The server refuses a search for words without the fields before them.
    let with_status = Coverage::With(vec![for_words(&["status"])]);
    assert_eq!(covered(&text, &["subject"]), with_status);
    assert_eq!(covered(&text, &["status"]), Coverage::No);
    assert_eq!(covered(&text, &["total"]), Coverage::No);
    let all = [on("text", vec![IndexKey::Text(vec![])])];
    let on_its_own = Coverage::With(vec![for_words(&[])]);
    assert_eq!(covered(&all, &["total"]), on_its_own);
    let both = [all[0].clone(), index("a", &["total"])];
    assert_eq!(covered(&both, &["total"]), Coverage::First);
    let either = [all[0].clone(), index("a", &["status", "total"])];
    let ways = Coverage::With(vec![for_words(&[]), needs(&["status"])]);
    assert_eq!(covered(&either, &["total"]), ways);
}
