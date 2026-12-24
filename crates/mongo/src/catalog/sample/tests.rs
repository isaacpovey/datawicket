use std::time::Instant as Clock;

use datawicket_core::{
    catalog::{Field, PathKind, ValueRange},
    value::Value,
};
use mongodb::bson::{
    Bson, DateTime, RawDocument, RawDocumentBuf, bson, doc, oid::ObjectId, rawdoc,
};

use super::*;

fn tally(documents: &[RawDocumentBuf]) -> Tally {
    let mut tally = Tally::default();
    documents.iter().for_each(|document| tally.add(document));
    tally
}

fn fields(documents: &[RawDocumentBuf]) -> Vec<Field> {
    let sampled = tally(documents).into_fields().into_iter();
    sampled.map(|sampled| sampled.field).collect()
}

fn raw(document: &mongodb::bson::Document) -> RawDocumentBuf {
    document.try_into().unwrap()
}

/// `shipping.country 0.5 string 0.75, null 0.25`
fn lines(documents: &[RawDocumentBuf]) -> Vec<String> {
    let line = |field: Field| {
        let types = field.types.iter();
        let types: Vec<_> = types
            .map(|it| format!("{} {}", it.name, it.share))
            .collect();
        let path = field.path.join(".");
        format!("{path} {} {}", field.presence, types.join(", "))
    };
    fields(documents).into_iter().map(line).collect()
}

fn text(value: &str) -> Value {
    Value::Text(value.to_owned())
}

#[test]
fn shares_are_of_the_documents_that_have_the_field() {
    let documents = [
        rawdoc! { "_id": 1, "total": 1.5, "shipping": { "country": "DE", "method": "express" } },
        rawdoc! { "_id": 2, "total": "1.5", "shipping": { "country": null } },
        rawdoc! { "_id": 3, "total": 2.5, "note": null, "shipping": { "country": "US" } },
        rawdoc! { "_id": 4, "total": 3_i64, "shipping": { "country": "DE" } },
        rawdoc! { "_id": 5 },
    ];
    assert_eq!(
        lines(&documents),
        [
            "_id 1 int 1",
            "total 0.8 double 0.5, long 0.25, string 0.25",
            "note 0.2 null 1",
            "shipping 0.8 object 1",
            "shipping.country 0.8 string 0.75, null 0.25",
            "shipping.method 0.2 string 1",
        ]
    );
    let fields = fields(&documents);
    let marked = |is: fn(&Field) -> bool| -> Vec<_> {
        let found = fields.iter().filter(|field| is(field));
        found.map(|field| field.path.join(".")).collect()
    };
    assert_eq!(marked(|field| field.nullable), ["note", "shipping.country"]);
    assert_eq!(marked(|field| field.in_primary_key), ["_id"]);
    assert_eq!(fields[4].examples, [text("DE"), text("US")]);
    assert_eq!(fields[2].examples, []);
}

#[test]
fn documents_in_arrays_are_the_parents_of_their_fields() {
    let documents = [
        rawdoc! { "items": [{ "sku": "a", "qty": 1 }, { "sku": "b" }], "tags": ["x", 1] },
        rawdoc! { "items": [{ "sku": "c" }, 7, { "sku": "d" }], "tags": [] },
        rawdoc! { "items": { "sku": "e" }, "tags": [["y", { "z": 1 }]] },
        rawdoc! { "items": [], "tags": [] },
    ];
    assert_eq!(
        lines(&documents),
        [
            "items 1 array of object or int 0.75, object 0.25",
            "items.sku 0.75 string 1",
            "items.qty 0.25 int 1",
            "tags 1 array of array or int or string 1",
        ]
    );
    assert_eq!(fields(&documents)[3].examples, [text("x"), Value::Int32(1)]);
    assert_eq!(lines(&[rawdoc! { "a": [] }]), ["a 1 array 1"]);
}

#[test]
fn a_document_counts_once_however_often_it_has_a_field() {
    let documents = [
        rawdoc! { "items": [{ "sku": 1 }, { "sku": 2 }] },
        rawdoc! { "items": [{}] },
    ];
    assert_eq!(lines(&documents)[1], "items.sku 0.5 int 1");

    // The ids of a map are merged into one name
    let maps = [map(0, 150), map(100, 250), rawdoc! { "by_id": {} }];
    let found = fields(&maps);
    let presences: Vec<_> = found.iter().map(|it| it.presence).collect();
    assert_eq!(presences, [1., 2. / 3., 2. / 3.]);
    let kinds: Vec<_> = found.iter().map(|it| it.path_kind).collect();
    let merged = PathKind::MergedNames;
    assert_eq!(kinds, [PathKind::OneField, merged, merged]);
}

/// Usual type, others, and the share of documents that are missed.
fn mixed(documents: &[Bson]) -> Option<(String, String, f64)> {
    let documents: Vec<_> = documents
        .iter()
        .map(|value| raw(&doc! { "a": value }))
        .collect();
    let mixed = fields(&documents).remove(0).mixed?;
    Some((mixed.usual, mixed.others.join(", "), mixed.missed))
}

#[test]
fn a_search_finds_a_document_by_any_value_in_an_array() {
    let nine_and_one = |usual: Bson, other: Bson| {
        let usual = std::iter::repeat_n(usual, 9);
        mixed(&usual.chain([other]).collect::<Vec<_>>())
    };
    let missed = |usual: &str, others: &str| Some((usual.to_owned(), others.to_owned(), 0.1));
    let both = || bson!([5, "five"]);
    // The types of all documents together say the same about these two
    let apart = nine_and_one(bson!([5]), bson!(["five"]));
    assert_eq!(apart, missed("number", "string"));
    assert_eq!(nine_and_one(both(), both()), None);

    assert_eq!(nine_and_one(bson!([5]), both()), None);
    assert_eq!(nine_and_one(5.into(), bson!([1.5])), None);
    assert_eq!(nine_and_one("a".into(), bson!(["b"])), None);
    assert_eq!(nine_and_one("a".into(), Bson::Symbol("b".to_owned())), None);
    let both_missed = nine_and_one(5.into(), bson!(["five", true]));
    assert_eq!(both_missed, missed("number", "bool, string"));
    // Nobody looks for these with a value
    for nothing in [Bson::Null, Bson::Undefined, bson!([]), bson!([null])] {
        assert_eq!(nine_and_one("a".into(), nothing), None);
    }
    assert_eq!(mixed(&[Bson::Null]), None);
}

#[test]
fn a_field_in_an_array_is_mixed_only_across_documents() {
    let sku = |values: &[Bson]| {
        let items: Vec<_> = values.iter().map(|value| bson!({ "sku": value })).collect();
        raw(&doc! { "items": items })
    };
    let one = sku(&[5.into(), "five".into()]);
    let mixed = |documents: &[RawDocumentBuf]| fields(documents).remove(1).mixed;
    assert_eq!(mixed(&[one.clone(), one.clone()]), None);
    let missed = mixed(&[one.clone(), one, sku(&["five".into()]), sku(&[5.into()])]);
    assert_eq!(missed.unwrap().missed, 0.25);
}

#[test]
fn odd_names_stay_apart() {
    let documents = [rawdoc! { "a.b": 1, "a": { "b": 2 }, "": { "": 3 }, "$c d": 4, "*": 5 }];
    let found = fields(&documents);
    // A field with this name is not a merged one
    assert!(found.iter().all(|it| it.path_kind == PathKind::OneField));
    let paths: Vec<_> = found.into_iter().map(|it| it.path).collect();
    let expected: [&[&str]; 7] = [
        &["a.b"],
        &["a"],
        &["a", "b"],
        &[""],
        &["", ""],
        &["$c d"],
        &["*"],
    ];
    assert_eq!(paths, expected);
}

/// An object whose names are `from..to`, each with the same kind of document.
fn map(from: usize, to: usize) -> RawDocumentBuf {
    let entries = (from..to).map(|id| (format!("id{id}"), bson!({ "seen": 1 })));
    raw(&doc! { "by_id": mongodb::bson::Document::from_iter(entries) })
}

#[test]
fn an_object_with_many_names_is_a_map() {
    let as_fields = lines(&[map(0, 200)]);
    assert_eq!(as_fields.len(), 1 + 2 * 200);
    assert_eq!(as_fields[1], "by_id.id0 1 object 1");

    let as_map = [
        "by_id 1 object 1",
        "by_id.* 1 object 1",
        "by_id.*.seen 1 int 1",
    ];
    assert_eq!(lines(&[map(0, 201)]), as_map);
    assert_eq!(lines(&[map(0, 150), map(100, 201), map(0, 1)]), as_map);
    // In an array, or below another map
    let around = |inside: &RawDocumentBuf| rawdoc! { "all": [inside.clone(), {}] };
    assert_eq!(
        lines(&[around(&map(0, 201))])[2..],
        ["all.by_id.* 1 object 1", "all.by_id.*.seen 1 int 1"]
    );
    // Whole documents have fields, however many
    let names = (0..300).map(|id| (format!("field{id}"), Bson::Int32(1)));
    assert_eq!(lines(&[raw(&names.collect())]).len(), 300);
}

#[test]
fn maps_that_are_only_large_together_are_one() {
    let shard = |from: usize| {
        let entries = (0..150).map(|at| (format!("id{}", from + at), Bson::Int32(1)));
        mongodb::bson::Document::from_iter(entries)
    };
    let users = (0..201).map(|user| (format!("user{user}"), bson!({ "seen": shard(user) })));
    let document = doc! { "users": mongodb::bson::Document::from_iter(users) };
    assert_eq!(
        lines(&[raw(&document)]),
        [
            "users 1 object 1",
            "users.* 1 object 1",
            "users.*.seen 1 object 1",
            "users.*.seen.* 1 int 1",
        ]
    );
}

#[test]
fn eight_names_deep_and_no_deeper() {
    let nested = |depth: usize| (0..depth).fold(rawdoc! {}, |inside, _| rawdoc! { "a": inside });
    assert_eq!(fields(&[nested(8)]).len(), 8);
    assert_eq!(fields(&[nested(100)]).len(), 8);
}

#[test]
fn five_different_short_examples() {
    let examples = |values: Vec<Bson>| {
        let documents: Vec<_> = values
            .iter()
            .map(|value| raw(&doc! { "a": value }))
            .collect();
        fields(&documents).remove(0).examples
    };
    let numbers = |numbers: &[i32]| {
        numbers
            .iter()
            .copied()
            .map(Value::Int32)
            .collect::<Vec<_>>()
    };
    assert_eq!(
        examples([3, 1, 3, 2, 5, 4, 6].map(Bson::from).to_vec()),
        numbers(&[3, 1, 2, 5, 4])
    );
    assert_eq!(examples(vec![f64::NAN.into(), f64::NAN.into()]).len(), 1);
    let long = "é".repeat(81);
    assert_eq!(
        examples(vec![long[2..].into(), long.as_str().into()]),
        [text(&"é".repeat(80)), text(&("é".repeat(79) + "…"))]
    );
}

/// Each is smaller than the next.
fn numbers_and_dates() -> Vec<Bson> {
    let decimal = |text: &str| Bson::Decimal128(text.parse().unwrap());
    let large = 9_007_199_254_740_993_i64;
    vec![
        f64::NAN.into(),
        f64::NEG_INFINITY.into(),
        decimal("-1E+6000"),
        f64::MIN.into(),
        (-large).into(),
        (-9_007_199_254_740_992.0).into(),
        Bson::Int32(-20),
        decimal("-3.5"),
        (-3.25).into(),
        decimal("-1E-6000"),
        Bson::Int64(0),
        f64::from_bits(1).into(),
        decimal("0.1"),
        // A little more than a tenth
        0.1.into(),
        Bson::Int32(1),
        decimal("9007199254740991.5"),
        9_007_199_254_740_992.0.into(),
        large.into(),
        1e300.into(),
        decimal("1E+301"),
        f64::INFINITY.into(),
        Bson::DateTime(DateTime::from_millis(-1)),
        Bson::DateTime(DateTime::MAX),
    ]
}

#[test]
fn the_range_covers_numbers_and_dates() {
    let range = |values: Vec<&Bson>| {
        let documents: Vec<_> = values
            .iter()
            .map(|value| raw(&doc! { "a": *value }))
            .collect();
        fields(&documents).remove(0).range
    };
    for pair in numbers_and_dates().windows(2) {
        let [smallest, largest] = pair else { panic!() };
        let expected = format!("{:?}", (range(vec![smallest]), range(vec![largest])));
        for both in [vec![smallest, largest], vec![largest, smallest]] {
            let found = range(both).unwrap();
            let alone = |value: Value| {
                Some(ValueRange {
                    smallest: value.clone(),
                    largest: value,
                })
            };
            let found = format!("{:?}", (alone(found.smallest), alone(found.largest)));
            assert_eq!(found, expected);
        }
    }
    let zeros = [
        Bson::Int32(0),
        (-0.0).into(),
        Bson::Decimal128("0E+3".parse().unwrap()),
    ];
    let zeros = range(zeros.iter().collect()).unwrap();
    assert_eq!(
        (zeros.smallest, zeros.largest),
        (Value::Int32(0), Value::Int32(0))
    );
    assert_eq!(range(vec![&"5".into(), &Bson::Null, &true.into()]), None);
}

#[test]
fn the_range_covers_arrays_and_maps() {
    let range = |smallest, largest| {
        Some(ValueRange {
            smallest: Value::Int32(smallest),
            largest: Value::Int32(largest),
        })
    };
    let counts = (0..300).map(|id| (format!("id{id}"), Bson::Int32(id - 7)));
    let document = doc! {
        "sizes": [5, "x", 2, 9],
        "items": [{ "qty": 3 }, { "qty": 1 }],
        "counts": mongodb::bson::Document::from_iter(counts),
    };
    let ranges = fields(&[raw(&document)]).into_iter().map(|it| it.range);
    assert_eq!(
        ranges.collect::<Vec<_>>(),
        [range(2, 9), None, range(1, 3), None, range(-7, 292)]
    );
}

#[test]
fn values_that_cannot_be_read_do_not_hide_the_others() {
    let patched = |document: RawDocumentBuf, (from, to): (&[u8], &[u8])| {
        let mut bytes = document.into_bytes();
        let at = bytes
            .windows(from.len())
            .position(|part| part == from)
            .unwrap();
        bytes[at..at + to.len()].copy_from_slice(to);
        RawDocumentBuf::from_bytes(bytes).unwrap()
    };
    let document = rawdoc! { "a": "text", "b": 1 };
    let bad_text = patched(document.clone(), (b"text", b"\xff\xfe\xff\xff"));
    assert_eq!(lines(&[bad_text]), ["a 1 string 1", "b 1 int 1"]);
    let bad_name = patched(document.clone(), (b"\x10b\0", b"\x10\xff\0"));
    assert_eq!(lines(&[bad_name]), ["a 1 string 1"]);
    let bad_type = patched(document.clone(), (b"\x10b\0", b"\x77b\0"));
    assert_eq!(lines(&[bad_type]), ["a 1 string 1"]);
    let twice = patched(document, (b"\x10b\0", b"\x10a\0"));
    assert_eq!(lines(&[twice]), ["a 1 int 0.5, string 0.5"]);

    let far = rawdoc! { "a": DateTime::from_millis(i64::MIN) };
    assert_eq!(lines(&[far]), ["a 1 date 1"]);
}

/// Every document brings names that no other one has, or one that is a megabyte long.
#[test]
fn hostile_documents_take_little_room_and_time() {
    let started = Clock::now();
    let mut names = Tally::default();
    for document in 0..60 {
        let fields = (0..20_000).map(|field| (format!("{document}-{field}"), Bson::Int32(1)));
        names.add(&raw(&fields.collect()));
    }
    assert!(names.bytes() <= tally::MAX_BYTES);
    assert!(names.into_fields().len() * 1024 <= tally::MAX_BYTES);

    let long_names = (0..60).map(|document| {
        let name = format!("{document}{}", "x".repeat(1_000_000));
        raw(&doc! { &name: { &name: { "a": 1 } } })
    });
    let long_names = tally(&long_names.collect::<Vec<_>>());
    let bytes = long_names
        .into_fields()
        .iter()
        .map(|it| it.field.path.concat().len())
        .sum::<usize>();
    assert!(bytes <= tally::MAX_BYTES);
    assert!(started.elapsed() < Duration::from_secs(20));
}

#[test]
fn ids_stay_whole_examples() {
    let id = ObjectId::from_bytes([7; 12]);
    let document: &RawDocument = &rawdoc! { "userId": id };
    let sampled = tally(&[document.to_owned()]).into_fields();
    assert_eq!(sampled[0].values, [Value::ObjectId([7; 12])]);
}
