//! The first three tests are adapted from dbflux `relaxed_json.rs` at commit
//! 9494af22a552e5fe50c557373bb8c3f9d223b652.

use mongodb::bson::{
    Binary, Bson, DateTime, Decimal128, Document, Regex, Timestamp, doc, oid::ObjectId,
    spec::BinarySubtype,
};

use super::{FilterError, MAX_BYTES, MAX_DEPTH, Problem, parse};
use crate::value::{to_bson, to_shell_text, to_value};

const ID: &str = "64b1f09a7c3d5e001f8822e7";

fn refused(typed: &str) -> Option<(Problem, usize)> {
    let error = parse(typed).err()?;
    Some((error.problem, error.at))
}

fn date(milliseconds: i64) -> Bson {
    Bson::DateTime(DateTime::from_millis(milliseconds))
}

fn regex(pattern: &str, options: &str) -> Bson {
    Bson::RegularExpression(Regex {
        pattern: pattern.try_into().unwrap(),
        options: options.try_into().unwrap(),
    })
}

fn decimal(text: &str) -> Bson {
    Bson::Decimal128(text.parse::<Decimal128>().unwrap())
}

fn binary(subtype: BinarySubtype, bytes: Vec<u8>) -> Bson {
    Bson::Binary(Binary { subtype, bytes })
}

#[test]
fn unquoted_keys_and_single_quotes() {
    assert_eq!(
        parse("{ status: 'failed', total: { $gt: 100 } }"),
        Ok(doc! { "status": "failed", "total": { "$gt": 100 } })
    );
}

#[test]
fn quoted_dotted_keys_are_kept() {
    assert_eq!(
        parse(r#"{ "price.amount": -1 }"#),
        Ok(doc! { "price.amount": -1 })
    );
}

#[test]
fn a_missing_value_is_an_error() {
    assert_eq!(refused("{ status: }"), Some((Problem::Unexpected, 10)));
}

fn assert_values<const CASES: usize>(cases: [(&str, Bson); CASES]) {
    for (typed, expected) in cases {
        let parsed = parse(&format!("{{ a: {typed}\n}}"));
        assert_eq!(parsed, Ok(doc! { "a": expected }), "{typed}");
    }
}

#[test]
fn json_values() {
    assert_values([
        ("null", Bson::Null),
        ("true", Bson::Boolean(true)),
        ("false", Bson::Boolean(false)),
        (
            "[1, [], {},]",
            Bson::Array(vec![1.into(), Bson::Array(vec![]), doc! {}.into()]),
        ),
        ("/* a */ 1 // }", Bson::Int32(1)),
    ]);
}

#[test]
fn numbers() {
    assert_values([
        ("0", Bson::Int32(0)),
        ("-2147483648", Bson::Int32(i32::MIN)),
        ("2147483648", Bson::Int64(2_147_483_648)),
        ("9007199254740993", Bson::Int64(9_007_199_254_740_993)),
        (
            "9223372036854775808",
            Bson::Double(9_223_372_036_854_775_808.0),
        ),
        ("1.5e-3", Bson::Double(0.0015)),
        (".5", Bson::Double(0.5)),
        ("+5", Bson::Int32(5)),
        ("Infinity", Bson::Double(f64::INFINITY)),
        ("-Infinity", Bson::Double(f64::NEG_INFINITY)),
        ("Double(5)", Bson::Double(5.0)),
        ("NumberInt('5')", Bson::Int32(5)),
        ("Int32(5)", Bson::Int32(5)),
        ("NumberLong(5)", Bson::Int64(5)),
        ("NumberLong('9223372036854775807')", Bson::Int64(i64::MAX)),
        ("Long('-9223372036854775808')", Bson::Int64(i64::MIN)),
        ("NumberDecimal('1.50E+600')", decimal("1.50E+600")),
        ("Decimal128(5)", decimal("5")),
    ]);
}

#[test]
fn text_and_patterns() {
    assert_values([
        (
            r#""a\"\u{0}\u2028\x41\u{1F600}""#,
            "a\"\0\u{2028}A\u{1F600}".into(),
        ),
        (r#"'it\'s \uD83D\uDE00\n'"#, "it's \u{1F600}\n".into()),
        ("/^a\\/b[/]$/im", regex("^a\\/b[/]$", "im")),
        ("RegExp('a', 'mi')", regex("a", "im")),
        ("new RegExp('a')", regex("a", "")),
        ("BSONRegExp('a', 'x')", regex("a", "x")),
    ]);
}

#[test]
fn dates_and_other_types() {
    assert_values([
        (
            "ISODate('2026-11-28T09:14:03.120Z')",
            date(1_795_857_243_120),
        ),
        (
            "ISODate('2026-11-28 10:14:03+01:00')",
            date(1_795_857_243_000),
        ),
        ("ISODate('2026-11-28T09:14:03')", date(1_795_857_243_000)),
        ("ISODate('2026-11-28')", date(1_795_824_000_000)),
        ("new Date('2026-11-28T09:14:03Z')", date(1_795_857_243_000)),
        ("new Date(-1)", date(-1)),
        (
            "Timestamp(1, 2)",
            Bson::Timestamp(Timestamp {
                time: 1,
                increment: 2,
            }),
        ),
        (
            "Timestamp({ t: 1, i: 2 })",
            Bson::Timestamp(Timestamp {
                time: 1,
                increment: 2,
            }),
        ),
        (
            "BinData(0, 'AP8=')",
            binary(BinarySubtype::Generic, vec![0, 255]),
        ),
        ("UUID('00000000-0000-0000-0000-000000000007')", {
            let bytes = [vec![0; 15], vec![7]].concat();
            binary(BinarySubtype::Uuid, bytes)
        }),
        ("BSONSymbol('a')", Bson::Symbol("a".to_owned())),
        ("MinKey()", Bson::MinKey),
        ("new MaxKey( )", Bson::MaxKey),
    ]);
}

#[test]
fn ids_and_not_a_number() {
    let not_a_number = parse("{ a: NaN }").unwrap();
    assert!(not_a_number.get_f64("a").unwrap().is_nan());
    let id = ObjectId::parse_str(ID).unwrap();
    for typed in [
        format!("ObjectId('{ID}')"),
        format!("new ObjectId(\"{ID}\")"),
    ] {
        assert_eq!(
            parse(&format!("{{ _id: {typed} }}")),
            Ok(doc! { "_id": id })
        );
    }
}

#[test]
fn field_names() {
    for (typed, name) in [
        ("$or", "$or"),
        ("_id", "_id"),
        ("größe", "größe"),
        ("0", "0"),
        ("''", ""),
        ("'items.0.sku'", "items.0.sku"),
        ("'constructor'", "constructor"),
        ("true", "true"),
    ] {
        assert_eq!(parse(&format!("{{ {typed}: 1 }}")), Ok(doc! { name: 1 }));
    }
    assert_eq!(parse(" \u{a0}{} // all"), Ok(Document::new()));
}

#[test]
fn what_is_not_data_is_refused() {
    use Problem::{
        BadArgument, ForbiddenField, NotADocument, NotALiteral, RepeatedField, Unexpected,
    };
    for (typed, problem, at) in [
        ("", NotADocument, 0),
        (" [1]", NotADocument, 1),
        ("a: 1", NotADocument, 0),
        ("{ a: 1 }, {}", Unexpected, 8),
        ("{ a: 1 }.b", Unexpected, 8),
        ("{ a: 1 };", Unexpected, 8),
        ("{ a: 1", Unexpected, 6),
        ("{ a: -Infinityextra }", Unexpected, 14),
        ("{ a: +Infinity5 }", Unexpected, 14),
        ("{ a 1 }", Unexpected, 4),
        ("{ a: 1 b: 2 }", Unexpected, 7),
        ("{ , }", Unexpected, 2),
        ("{ a }", Unexpected, 4),
        ("{ ...a }", Unexpected, 2),
        ("{ a: [...b] }", Unexpected, 9),
        ("{ [a]: 1 }", Unexpected, 2),
        ("{ a() { } }", Unexpected, 3),
        ("{ a: `b` }", Unexpected, 5),
        ("{ a: 'b\n' }", Unexpected, 5),
        ("{ a: '\\1' }", Unexpected, 5),
        ("{ a: '\\uD83D' }", Unexpected, 5),
        ("{ a: '\\u{110000}' }", Unexpected, 5),
        ("{ a: '\\x+1' }", Unexpected, 5),
        ("{ a: /b }", Unexpected, 5),
        ("{ a: /b/g }", Unexpected, 5),
        ("{ a: /b/ii }", Unexpected, 5),
        ("{ a: 010 }", Unexpected, 5),
        ("{ a: 0x10 }", Unexpected, 6),
        ("{ a: 1n }", Unexpected, 6),
        ("{ a: 1 + 1 }", Unexpected, 7),
        ("{ a: --1 }", Unexpected, 5),
        ("{ a: 1e999 }", Unexpected, 5),
        ("{ a: 1 /* }", Unexpected, 7),
        ("{ a: b }", NotALiteral, 5),
        ("{ a: undefined }", NotALiteral, 5),
        ("{ a: process.exit() }", NotALiteral, 5),
        ("{ a: fetch('b') }", NotALiteral, 5),
        ("{ a: (1) }", Unexpected, 5),
        ("{ a: function() {} }", NotALiteral, 5),
        ("{ a: () => 1 }", Unexpected, 5),
        ("{ a: Code('b') }", NotALiteral, 5),
        ("{ a: Date('2026-11-28') }", NotALiteral, 5),
        ("{ a: new Function('b') }", NotALiteral, 5),
        ("{ a: ObjectId.createFromTime(1) }", NotALiteral, 5),
        ("{ a: MinKey().str }", Unexpected, 13),
        ("{ a: ObjectId() }", BadArgument, 5),
        ("{ a: ObjectId('b') }", BadArgument, 5),
        ("{ a: ObjectId(ObjectId()) }", BadArgument, 14),
        ("{ a: ISODate() }", BadArgument, 5),
        ("{ a: ISODate('soon') }", BadArgument, 5),
        ("{ a: new Date() }", BadArgument, 5),
        ("{ a: new Date('2026-11-28T09:14:03') }", BadArgument, 5),
        ("{ a: NumberInt(2147483648) }", BadArgument, 5),
        ("{ a: NumberLong(1.5) }", BadArgument, 5),
        ("{ a: NumberLong('9223372036854775808') }", BadArgument, 5),
        ("{ a: NumberDecimal('') }", BadArgument, 5),
        ("{ a: Timestamp(-1, 0) }", BadArgument, 5),
        ("{ a: BinData(256, '') }", BadArgument, 5),
        ("{ a: UUID() }", BadArgument, 5),
        ("{ a: RegExp('b', 'g') }", BadArgument, 5),
        ("{ a: MinKey(1) }", BadArgument, 5),
        ("{ a: 1, 'a': 2 }", RepeatedField, 8),
        ("{ a: { b: 1, b: 2 } }", RepeatedField, 13),
        ("{ __proto__: {} }", ForbiddenField, 2),
        ("{ a: { '__proto__': {} } }", ForbiddenField, 7),
        ("{ '\\x5f_proto__': 1 }", ForbiddenField, 2),
        ("{ 'a\\0': 1 }", ForbiddenField, 2),
    ] {
        assert_eq!(refused(typed), Some((problem, at)), "{typed}");
    }
}

#[test]
fn length_and_depth_are_limited() {
    let long = |length: usize| format!("{{ a: '{}' }}", "b".repeat(length - 9));
    assert_eq!(refused(&long(MAX_BYTES)), None);
    assert_eq!(refused(&long(MAX_BYTES + 1)), Some((Problem::TooLong, 0)));

    let deep = |depth: usize| {
        let around = depth - 1;
        format!("{{ a: {}{} }}", "[".repeat(around), "]".repeat(around))
    };
    assert_eq!(refused(&deep(MAX_DEPTH)), None);
    assert!(matches!(
        parse(&deep(MAX_DEPTH + 1)),
        Err(FilterError {
            problem: Problem::TooDeep,
            ..
        })
    ));
    let endless = "{a:".repeat(MAX_BYTES / 3);
    assert!(matches!(refused(&endless), Some((Problem::TooDeep, _))));
}

/// A value copied from a result can go straight into a filter.
#[test]
fn shell_text_is_read_back() {
    let document = doc! {
        "0": Bson::Null,
        "a.b": [1, 2_i64, 5.0, -0.5, f64::INFINITY, f64::NEG_INFINITY],
        "$c": { "text": "a\"b\\c\n\0\u{2028}é$", "empty": {}, "none": [] },
        "id": ObjectId::parse_str(ID).unwrap(),
        "dates": [date(0), date(-62_167_219_200_001), date(8_640_000_000_000_000)],
        "regex": regex("^a/b\\d$", "im"),
        "timestamp": Timestamp { time: u32::MAX, increment: 7 },
        "decimals": [decimal("-1.50E+600"), decimal("NaN"), decimal("-Infinity")],
        "binaries": [
            binary(BinarySubtype::Uuid, vec![7; 16]),
            binary(BinarySubtype::Uuid, vec![7; 3]),
            binary(BinarySubtype::UserDefined(0x80), vec![]),
        ],
        "symbol": Bson::Symbol("a".to_owned()),
        "ends": [Bson::MinKey, Bson::MaxKey],
    };
    let raw = mongodb::bson::RawDocumentBuf::try_from(&document).unwrap();
    let value = to_value((&*raw).into()).unwrap();
    let parsed = parse(&to_shell_text(&value).unwrap()).unwrap();
    assert_eq!(Bson::Document(parsed), to_bson(&value).unwrap());
}
