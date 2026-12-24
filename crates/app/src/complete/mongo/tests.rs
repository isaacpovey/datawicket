mod accepted;
pub mod activity;
mod hints;
mod odd;
mod operators;
mod speed;
mod table;

use datawicket_core::catalog::{CompletionData, CompletionObject, ObjectKind};
use datawicket_mongo::ScriptObject;

use super::*;
use crate::complete::{Insertion, Suggestion, SuggestionKind};

/// The text without the cursor, and where the cursor was.
fn at_cursor(marked: &str) -> (String, usize) {
    let cursor = marked.find('‸').unwrap();
    (marked.replace('‸', ""), cursor)
}

fn answer_with(marked: &str, samples: &Samples) -> Answer {
    let (text, cursor) = at_cursor(marked);
    complete(CompleteRequest {
        text: &text,
        cursor,
        catalog: &activity::catalog(),
        samples,
        database: activity::DATABASE,
        usage: &Usage::default(),
    })
}

fn answer(marked: &str) -> Answer {
    answer_with(marked, &activity::samples())
}

fn labels(marked: &str) -> Vec<String> {
    let suggestions = answer(marked).suggestions;
    suggestions.into_iter().map(|it| it.label).collect()
}

fn check(table: &[(&str, &[&str])]) {
    let wrong: Vec<_> = table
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

#[test]
fn a_collection_is_known_by_its_name_whatever_is_in_it() {
    let list = ObjectRef {
        kind: ObjectKind::Collection,
        path: vec![
            activity::DATABASE.to_owned(),
            r#"the "5%" \ list"#.to_owned(),
        ],
    };
    let in_filter = filter_lead(&list).unwrap() + "{ gr‸";
    let greeting = &["greeting"][..];
    check(&[
        (&in_filter, greeting),
        (
            r#"db.getCollection('the "5%" \\ list').find({ gr‸ })"#,
            greeting,
        ),
        (r#"db["the \"5%\" \\ list"].find({ gr‸ })"#, greeting),
        (
            r"db.getSiblingDB('activit\u0079').carts.find({ sta‸ })",
            &["status"],
        ),
    ]);
}

#[test]
fn the_first_suggestions_fit_the_place() {
    check(table::FIRST_SUGGESTIONS);
}

#[test]
fn variables_are_followed() {
    check(table::VARIABLES);
}

#[test]
fn a_stage_sees_the_fields_that_the_ones_before_it_leave() {
    for (marked, expected) in table::STAGES {
        let mut found = labels(marked);
        found.sort();
        let mut expected = expected.to_vec();
        expected.sort_unstable();
        assert_eq!(found, expected, "{marked}");
    }
}

#[test]
fn nothing_is_suggested_where_nothing_is_known() {
    let wrong: Vec<_> = table::NOTHING
        .iter()
        .map(|marked| (marked, labels(marked)))
        .filter(|(_, found)| !found.is_empty())
        .collect();
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[test]
fn what_would_not_work_is_not_suggested() {
    for (marked, wrong) in table::WRONG {
        let found = labels(marked);
        let wrong: Vec<_> = found.iter().filter(|it| wrong.contains(&&***it)).collect();
        assert!(wrong.is_empty(), "{marked}\n    {wrong:?}");
    }
}

#[test]
fn a_detail_says_what_a_field_holds_and_how_often_it_is_there() {
    for (marked, expected) in table::DETAILS {
        let first = answer(marked).suggestions.into_iter().next();
        assert_eq!(first.unwrap().detail, *expected, "{marked}");
    }
}

/// The text after the first suggestion is accepted, with the cursor in it.
fn accept(marked: &str) -> Option<String> {
    let (text, _) = at_cursor(marked);
    let first = answer(marked).suggestions.into_iter().next()?;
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
fn accepting_replaces_the_word_and_writes_valid_javascript() {
    let wrong: Vec<_> = accepted::ACCEPTED
        .iter()
        .map(|(marked, expected)| (marked, expected, accept(marked)))
        .filter(|(_, expected, found)| found.as_deref() != Some(**expected))
        .collect();
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// Behind a collection only its own methods are in the way, and not those of the database.
#[test]
fn a_collection_with_the_name_of_a_method_is_written_as_a_collection() {
    let names = ["fs.find", "fs.version"].map(|name| CompletionObject {
        object: activity::collection(activity::DATABASE, name),
        fields: vec![],
        sampled_documents: None,
    });
    let catalog = Catalog::new(CompletionData {
        objects: names.into(),
        ..CompletionData::default()
    });
    for (text, label, expected) in [
        ("db.fs.fi", "find", "getCollection(\"find\")"),
        ("db.fs.ver", "version", "version"),
        ("db.fs", "fs.find", "getCollection(\"fs.find\")"),
        ("db.fs", "fs.version", "fs.version"),
    ] {
        let found = complete(CompleteRequest {
            text,
            cursor: text.len(),
            catalog: &catalog,
            samples: &Samples::default(),
            database: activity::DATABASE,
            usage: &Usage::default(),
        });
        let is_it = |it: &&Suggestion| it.kind == SuggestionKind::Table && it.label == label;
        let collection = found.suggestions.iter().find(is_it).unwrap();
        assert_eq!(collection.inserts.text, expected, "{text}");
    }
}

/// The script and the popup of `02-mongo-playground.webp`.
#[test]
fn the_mockup_has_this_popup() {
    let answer = answer(table::MOCKUP);
    let rows = answer.suggestions.iter().take(4);
    let rows: Vec<_> = rows.map(|it| (&*it.label, &*it.detail)).collect();
    assert_eq!(
        rows,
        [
            ("plan", "object, 98%"),
            ("plan.tier", "string, 98%"),
            ("plan.seats", "int, 61%"),
            ("plan.renewsAt", "date, 61%"),
        ]
    );
    assert_eq!(answer.note.as_deref(), Some("From 1,000 sampled users"));
}

#[test]
fn a_collection_without_a_sample_has_methods_and_is_asked_about() {
    let nothing = Samples::default();
    let methods = answer_with("db.carts.‸", &nothing);
    assert_eq!(methods.suggestions[0].label, "find");
    assert_eq!(methods.unsampled, []);

    let filter = answer_with("db.carts.find({ st‸ })", &nothing);
    assert!(filter.suggestions.is_empty());
    assert_eq!(
        filter.unsampled,
        [activity::collection("activity", "carts")]
    );

    let joined = "db.carts.aggregate([{ $lookup: { from: 'users', as: 'user' } }, { $match: { ‸";
    let joined = answer_with(joined, &nothing).unsampled;
    let expected = ["carts", "users"].map(|name| activity::collection("activity", name));
    assert_eq!(joined, expected);

    let unknown = answer_with("db.nowhere.find({ ‸ })", &nothing).unsampled;
    assert_eq!(unknown, []);
}

#[test]
fn an_empty_collection_is_not_asked_about_again() {
    let empty = activity::samples_of(0);
    let answer = answer_with("db.carts.find({ st‸ })", &empty);
    assert_eq!(answer.unsampled, []);
    assert!(
        answer
            .suggestions
            .iter()
            .all(|it| it.label.starts_with('$'))
    );
}

#[test]
fn what_you_use_most_goes_first_among_equals() {
    let (text, cursor) = at_cursor("db.users.find({ ‸ })");
    let mut usage = Usage::default();
    count_uses("db.users.find({ country: 'DE' })", &mut usage);
    let found = complete(CompleteRequest {
        text: &text,
        cursor,
        catalog: &activity::catalog(),
        samples: &activity::samples(),
        database: activity::DATABASE,
        usage: &usage,
    });
    assert_eq!(found.suggestions[0].label, "country");
}

/// The rest of the names that a script is followed through is in the tables.
#[test]
fn every_method_that_is_followed_exists() {
    let followed = [
        (ScriptObject::Cursor, reader::SAME_DOCUMENTS),
        (ScriptObject::Collection, reader::FIND_AND_CHANGE),
    ];
    for (object, names) in followed {
        for name in names {
            assert!(object.methods().any(|it| it.name == *name), "{name}");
        }
    }
}
