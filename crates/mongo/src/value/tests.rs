use base64::{Engine, engine::general_purpose::STANDARD};
use datawicket_core::value::Value;
use mongodb::bson::{
    Bson, RawBsonRef, RawDocument, RawDocumentBuf, doc,
    raw::{RawBson, cstr},
};
use proptest::{collection::vec, prelude::*};
use time::{Date, OffsetDateTime, Time, macros::datetime};
use uuid::Uuid;

use super::{
    MAX_DEPTH, ValueError, field_name_text, from_shell_text, plain_name, to_bson, to_extended_json,
    to_shell_text, to_value,
};

/// A value as the server sends it: its type byte and its payload.
type Element = (u8, Vec<u8>);

fn string(text: &str) -> Vec<u8> {
    let length = i32::try_from(text.len() + 1).unwrap();
    [&length.to_le_bytes(), text.as_bytes(), &[0]].concat()
}

fn document(fields: &[(String, Element)]) -> Vec<u8> {
    let elements: Vec<u8> = fields
        .iter()
        .flat_map(|(name, (kind, payload))| [&[*kind], name.as_bytes(), &[0], payload].concat())
        .collect();
    let length = i32::try_from(elements.len() + 5).unwrap();
    [&length.to_le_bytes()[..], &elements, &[0]].concat()
}

fn array(items: Vec<Element>) -> Vec<u8> {
    let fields: Vec<_> = items
        .into_iter()
        .enumerate()
        .map(|(index, item)| (index.to_string(), item))
        .collect();
    document(&fields)
}

fn binary(subtype: u8, bytes: &[u8]) -> Vec<u8> {
    const OLD: u8 = 2;
    let length = |bytes: &[u8]| i32::try_from(bytes.len()).unwrap().to_le_bytes();
    let bytes = match subtype {
        OLD => [&length(bytes), bytes].concat(),
        _ => bytes.to_vec(),
    };
    [&length(&bytes)[..], &[subtype], &bytes].concat()
}

fn code_with_scope(code: &str, scope: &[u8]) -> Element {
    let body = [&string(code)[..], scope].concat();
    let length = i32::try_from(body.len() + 4).unwrap();
    (0x0F, [&length.to_le_bytes()[..], &body].concat())
}

fn c_string() -> impl Strategy<Value = String> {
    "[^\\x00]{0,8}"
}

fn milliseconds() -> impl Strategy<Value = i64> {
    prop_oneof![
        any::<i64>(),
        -70_000_000_000_000..260_000_000_000_000_i64,
        Just(i64::MIN),
        Just(i64::MAX)
    ]
}

fn double() -> impl Strategy<Value = f64> {
    prop_oneof![
        any::<u64>().prop_map(f64::from_bits),
        Just(-0.0),
        Just(f64::NAN)
    ]
}

fn decimal() -> impl Strategy<Value = [u8; 16]> {
    let canonical = "-?[0-9]{1,30}(\\.[0-9]{1,4})?(E[+-]?[0-9]{1,3})?"
        .prop_map(|text| text.parse::<mongodb::bson::Decimal128>().unwrap().bytes());
    prop_oneof![any::<[u8; 16]>(), canonical]
}

fn scalar() -> impl Strategy<Value = Element> {
    prop_oneof![
        double().prop_map(|value| (0x01, value.to_le_bytes().to_vec())),
        any::<String>().prop_map(|text| (0x02, string(&text))),
        (any::<u8>(), vec(any::<u8>(), 0..20))
            .prop_map(|(kind, bytes)| (0x05, binary(kind, &bytes))),
        (0..6_u8, any::<[u8; 16]>()).prop_map(|(kind, bytes)| (0x05, binary(kind, &bytes))),
        Just((0x06, vec![])),
        any::<[u8; 12]>().prop_map(|id| (0x07, id.to_vec())),
        any::<bool>().prop_map(|value| (0x08, vec![u8::from(value)])),
        milliseconds().prop_map(|date| (0x09, date.to_le_bytes().to_vec())),
        Just((0x0A, vec![])),
        (c_string(), c_string()).prop_map(|(pattern, options)| {
            (
                0x0B,
                [pattern.as_bytes(), &[0], options.as_bytes(), &[0]].concat(),
            )
        }),
        (any::<String>(), any::<[u8; 12]>())
            .prop_map(|(namespace, id)| (0x0C, [string(&namespace), id.to_vec()].concat())),
        any::<String>().prop_map(|code| (0x0D, string(&code))),
        any::<String>().prop_map(|symbol| (0x0E, string(&symbol))),
        any::<i32>().prop_map(|value| (0x10, value.to_le_bytes().to_vec())),
        any::<u64>().prop_map(|value| (0x11, value.to_le_bytes().to_vec())),
        any::<i64>().prop_map(|value| (0x12, value.to_le_bytes().to_vec())),
        decimal().prop_map(|value| (0x13, value.to_vec())),
        Just((0xFF, vec![])),
        Just((0x7F, vec![])),
    ]
}

fn fields(
    element: impl Strategy<Value = Element>,
) -> impl Strategy<Value = Vec<(String, Element)>> {
    vec((c_string(), element), 0..8).prop_map(|mut fields| {
        let mut seen = std::collections::HashSet::new();
        fields.retain(|(name, _)| seen.insert(name.clone()));
        fields
    })
}

fn element() -> impl Strategy<Value = Element> {
    scalar().prop_recursive(4, 64, 8, |inner| {
        prop_oneof![
            fields(inner.clone()).prop_map(|fields| (0x03, document(&fields))),
            vec(inner.clone(), 0..8).prop_map(|items| (0x04, array(items))),
            (any::<String>(), fields(inner))
                .prop_map(|(code, scope)| code_with_scope(&code, &document(&scope))),
        ]
    })
}

fn read(bytes: &[u8]) -> Result<Value, ValueError> {
    to_value(RawBsonRef::Document(
        RawDocument::from_bytes(bytes).unwrap(),
    ))
}

fn written(value: &Value) -> Vec<u8> {
    let RawBson::Document(document) = to_bson(value).unwrap().try_into().unwrap() else {
        panic!("not a document");
    };
    document.into_bytes()
}

proptest! {
    #[test]
    fn a_document_comes_back_with_the_same_bytes(fields in fields(element())) {
        let bytes = document(&fields);
        prop_assert_eq!(written(&read(&bytes).unwrap()), bytes);
    }

    #[test]
    fn fields_keep_their_order(fields in fields(scalar())) {
        let Value::Document(values) = read(&document(&fields)).unwrap() else {
            panic!("not a document");
        };
        let expected: Vec<_> = fields.into_iter().map(|(name, _)| name).collect();
        let names: Vec<_> = values.into_iter().map(|(name, _)| name).collect();
        prop_assert_eq!(names, expected);
    }

    #[test]
    fn broken_bytes_never_panic(mut bytes in fields(element()).prop_map(|fields| document(&fields)), at in any::<prop::sample::Index>(), byte in any::<u8>()) {
        let at = at.index(bytes.len());
        bytes[at] = byte;
        if let Ok(document) = RawDocument::from_bytes(&bytes) {
            let _read = to_value(RawBsonRef::Document(document));
        }
    }
}

fn tagged(type_name: &str, text: &str) -> Value {
    Value::Tagged {
        type_name: type_name.to_owned(),
        text: text.to_owned(),
    }
}

fn from_bson(bson: Bson) -> Value {
    let raw = RawBson::try_from(bson).unwrap();
    to_value(raw.as_raw_bson_ref()).unwrap()
}

#[test]
fn numbers_keep_their_type() {
    assert_eq!(from_bson(Bson::Int32(5)), Value::Int32(5));
    assert_eq!(from_bson(Bson::Int64(5)), Value::Int64(5));
    assert_eq!(from_bson(Bson::Double(5.0)), Value::Double(5.0));
    assert_eq!(
        from_bson(Bson::Decimal128("5.00".parse().unwrap())),
        Value::Decimal("5.00".to_owned())
    );
}

#[test]
fn dates_past_the_year_9999_stay_exact() {
    let date = |milliseconds| Bson::DateTime(mongodb::bson::DateTime::from_millis(milliseconds));
    assert_eq!(
        from_bson(date(0)),
        Value::TimestampTz(OffsetDateTime::UNIX_EPOCH)
    );
    assert_eq!(
        from_bson(date(i64::MAX)),
        tagged("date", "9223372036854775807")
    );
}

#[test]
fn repeated_names_are_shown_and_never_written_back() {
    let bytes = document(&[
        ("total".to_owned(), (0x10, vec![1, 0, 0, 0])),
        ("total".to_owned(), (0x10, vec![2, 0, 0, 0])),
    ]);
    let value = read(&bytes).unwrap();
    assert_eq!(
        value,
        Value::Document(vec![
            ("total".to_owned(), Value::Int32(1)),
            ("total".to_owned(), Value::Int32(2)),
        ])
    );
    assert_eq!(to_bson(&value), Err(ValueError::RepeatedField));
}

fn nested(levels: usize) -> Vec<u8> {
    (1..levels).fold(document(&[]), |inner, _| {
        document(&[("a".to_owned(), (0x03, inner))])
    })
}

#[test]
fn nesting_has_a_limit() {
    assert!(read(&nested(MAX_DEPTH)).is_ok());
    assert_eq!(read(&nested(MAX_DEPTH + 1)), Err(ValueError::TooDeep));
    assert_eq!(read(&nested(2_000)), Err(ValueError::TooDeep));

    let array = (0..=MAX_DEPTH).fold(Value::Null, |inner, _| Value::Array(vec![inner]));
    assert_eq!(to_bson(&array), Err(ValueError::TooDeep));
}

/// Scopes hold documents that can hold code with a scope of its own.
#[test]
fn nesting_inside_scopes_has_the_same_limit() {
    let nested = |levels| {
        (1..levels).fold(document(&[]), |scope, _| {
            document(&[("f".to_owned(), code_with_scope("", &scope))])
        })
    };
    assert!(read(&nested(MAX_DEPTH)).is_ok_and(|value| to_bson(&value).is_ok()));
    let bytes = nested(MAX_DEPTH + 1);
    assert_eq!(read(&bytes), Err(ValueError::TooDeep));

    let scope = STANDARD.encode(&bytes);
    let code = tagged("codeWithScope", &format!("{scope}:f()"));
    assert_eq!(to_bson(&code), Err(ValueError::TooDeep));
}

#[test]
fn regex_options_inside_a_scope_keep_their_order() {
    let regex = document(&[("r".to_owned(), (0x0B, b"^a\0xi\0".to_vec()))]);
    let bytes = document(&[("f".to_owned(), code_with_scope("f()", &regex))]);
    assert_eq!(written(&read(&bytes).unwrap()), bytes);
}

#[test]
fn repeated_names_inside_a_scope_are_shown_and_never_written_back() {
    let scope = document(&[
        ("total".to_owned(), (0x10, vec![1, 0, 0, 0])),
        ("total".to_owned(), (0x10, vec![2, 0, 0, 0])),
    ]);
    let nested = document(&[("order".to_owned(), (0x03, scope.clone()))]);
    for scope in [scope, nested] {
        let value = read(&document(&[(
            "f".to_owned(),
            code_with_scope("f()", &scope),
        )]))
        .unwrap();
        let shown = tagged("codeWithScope", &format!("{}:f()", STANDARD.encode(&scope)));
        assert_eq!(value, Value::Document(vec![("f".to_owned(), shown)]));
        assert_eq!(to_bson(&value), Err(ValueError::RepeatedField));
    }
}

#[test]
fn text_that_is_not_utf8_is_refused() {
    let bytes = document(&[("name".to_owned(), (0x02, vec![2, 0, 0, 0, 0xFF, 0]))]);
    assert_eq!(read(&bytes), Err(ValueError::Malformed));
}

#[test]
fn values_mongodb_cannot_hold_are_refused() {
    let date = Date::MIN;
    for value in [
        Value::Date(date),
        Value::Time(Time::MIDNIGHT),
        Value::Timestamp(date.midnight()),
        Value::Json("{}".to_owned()),
    ] {
        assert!(matches!(to_bson(&value), Err(ValueError::NoBsonType(_))));
    }
    assert_eq!(
        to_bson(&Value::TimestampTz(
            datetime!(2024-02-03 04:05:06.000_001 UTC)
        )),
        Err(ValueError::TooPrecise)
    );
}

#[test]
fn text_that_does_not_fit_its_type_is_refused() {
    let digits = "1".repeat(35);
    for value in [
        Value::Decimal(String::new()),
        Value::Decimal("-.".to_owned()),
        Value::Decimal("e5".to_owned()),
        Value::Decimal("lots".to_owned()),
        Value::Decimal(digits),
        tagged("regex", "shop"),
        tagged("timestamp", "1"),
        tagged("timestamp", "-1:0"),
        tagged("dbPointer", "shop.orders"),
        tagged("binary", "zz:AAAA"),
        tagged("binary", "03:?"),
        tagged("codeWithScope", "AAAA:f()"),
        tagged("date", "today"),
        tagged("decimal128", "AAAA"),
        tagged("inet", "10.0.0.1"),
    ] {
        assert!(
            matches!(to_bson(&value), Err(ValueError::InvalidText(_))),
            "{value:?}"
        );
    }
}

fn assert_shell_text<const N: usize>(cases: [(Value, &str); N]) {
    for (value, expected) in cases {
        assert_eq!(to_shell_text(&value).as_deref(), Ok(expected));
    }
}

#[test]
fn shell_text_of_plain_values() {
    let text = |text: &str| Value::Text(text.to_owned());
    let uuid = Uuid::from_u128(0x0011_2233_4455_6677_8899_aabb_ccdd_eeff);
    assert_shell_text([
        (Value::Null, "null"),
        (Value::Bool(true), "true"),
        (Value::Int32(-5), "-5"),
        (Value::Int64(5), r#"NumberLong("5")"#),
        (Value::Double(5.0), "Double(5.0)"),
        (Value::Double(-0.0), "Double(-0.0)"),
        (Value::Double(0.1), "0.1"),
        (Value::Double(f64::NAN), "NaN"),
        (Value::Double(f64::NEG_INFINITY), "-Infinity"),
        (
            Value::Decimal("1.50".to_owned()),
            r#"NumberDecimal("1.50")"#,
        ),
        (text("a\"b\\\n"), r#""a\"b\\\n""#),
        (Value::Bytes(vec![0, 1, 2]), r#"BinData(0, "AAEC")"#),
        (
            Value::Uuid(uuid),
            r#"UUID("00112233-4455-6677-8899-aabbccddeeff")"#,
        ),
        (
            Value::ObjectId([0xAB; 12]),
            r#"ObjectId("abababababababababababab")"#,
        ),
        (
            Value::TimestampTz(datetime!(2024-02-03 04:05:06.120 +02:00)),
            r#"ISODate("2024-02-03T02:05:06.12Z")"#,
        ),
        (Value::Array(vec![]), "[]"),
        (
            Value::Array(vec![Value::Int32(1), text("a")]),
            r#"[1, "a"]"#,
        ),
        (Value::Document(vec![]), "{}"),
    ]);
}

#[test]
fn shell_text_of_tagged_values() {
    assert_shell_text([
        (tagged("binary", "03:AAEC"), r#"BinData(3, "AAEC")"#),
        (
            tagged("date", "300000000000000"),
            "new Date(300000000000000)",
        ),
        (tagged("regex", "/^a/b$/ix"), r#"BSONRegExp("^a/b$", "ix")"#),
        (tagged("timestamp", "7:1"), "Timestamp({ t: 7, i: 1 })"),
        (tagged("code", "f()"), r#"Code("f()")"#),
        (tagged("symbol", "a"), r#"BSONSymbol("a")"#),
        (tagged("minKey", "minKey"), "MinKey()"),
        (tagged("maxKey", "maxKey"), "MaxKey()"),
        (tagged("undefined", "undefined"), "undefined"),
        (
            tagged("dbPointer", "shop.orders:000102030405060708090a0b"),
            r#"DBPointer("shop.orders", ObjectId("000102030405060708090a0b"))"#,
        ),
    ]);
}

#[test]
fn shell_text_stops_where_javascript_dates_do() {
    let date = |milliseconds: i64| tagged("date", &milliseconds.to_string());
    let last = 8_640_000_000_000_000;
    assert_shell_text([
        (date(last), "new Date(8640000000000000)"),
        (date(-last), "new Date(-8640000000000000)"),
    ]);
    let scope = RawDocumentBuf::try_from(doc! {
        "at": mongodb::bson::DateTime::from_millis(last + 1),
    });
    let scope = STANDARD.encode(scope.unwrap().as_bytes());
    for value in [
        date(last + 1),
        date(-last - 1),
        date(i64::MIN),
        Value::Array(vec![date(last + 1)]),
        Value::Document(vec![("at".to_owned(), date(last + 1))]),
        tagged("codeWithScope", &format!("{scope}:f()")),
    ] {
        assert_eq!(to_shell_text(&value), Err(ValueError::NoShellDate));
    }
}

#[test]
fn shell_text_quotes_field_names_that_need_it() {
    let names = ["_id", "$set", "a1", "1a", "a-b", "", "é", "__proto__"];
    let value = Value::Document(
        names
            .into_iter()
            .map(|name| (name.to_owned(), Value::Null))
            .collect(),
    );
    assert_eq!(
        to_shell_text(&value).as_deref(),
        Ok(
            r#"{ _id: null, $set: null, a1: null, "1a": null, "a-b": null, "": null, "é": null, ["__proto__"]: null }"#
        )
    );
}

#[test]
fn shell_text_is_refused_when_objects_would_change_the_order() {
    let numbered = |names: &[&str]| {
        let fields = names.iter().map(|name| ((*name).to_owned(), Value::Null));
        Value::Document(fields.collect())
    };
    let kept = [
        &["0", "7", "10", "4294967294", "a"][..],
        &["a", "07", "-1", "1.5", "4294967295"],
    ];
    for names in kept {
        assert!(to_shell_text(&numbered(names)).is_ok(), "{names:?}");
    }
    for names in [&["a", "7"][..], &["10", "9"], &["a", "4294967294"]] {
        let document = numbered(names);
        let nested = Value::Array(vec![Value::Document(vec![(
            "b".to_owned(),
            document.clone(),
        )])]);
        for value in [document, nested] {
            assert_eq!(
                to_shell_text(&value),
                Err(ValueError::NoShellOrder),
                "{names:?}"
            );
        }
    }
}

#[test]
fn shell_text_shows_the_scope_of_code() {
    let scope = RawDocumentBuf::try_from(doc! { "a": 1_i64 }).unwrap();
    let mut holder = RawDocumentBuf::new();
    holder.append(
        cstr!("f"),
        RawBsonRef::JavaScriptCodeWithScope(mongodb::bson::raw::RawJavaScriptCodeWithScopeRef {
            code: "a",
            scope: &scope,
        }),
    );
    assert_eq!(
        to_shell_text(&read(holder.as_bytes()).unwrap()).as_deref(),
        Ok(r#"{ f: Code("a", { a: NumberLong("1") }) }"#)
    );
}

#[test]
fn names_that_could_pass_for_other_words_are_quoted() {
    let cases = [
        ("carts", "carts"),
        ("system.views", "system.views"),
        ("old-carts_2", "old-carts_2"),
        ("bücher", "bücher"),
        ("old carts", r#""old carts""#),
        ("carts\" and 3 more", r#""carts\" and 3 more""#),
        ("carts\nevents", r#""carts\nevents""#),
        ("", r#""""#),
    ];
    for (name, shown) in cases {
        assert_eq!(plain_name(name), shown);
    }
}

#[test]
fn field_names_are_quoted_only_when_they_have_to_be() {
    for (name, expected) in [
        ("userId", "userId"),
        ("$set", "$set"),
        ("shipping.method", "\"shipping.method\""),
        ("0", "\"0\""),
        ("it's", "\"it's\""),
    ] {
        assert_eq!(field_name_text(name), expected);
    }
}

#[test]
fn extended_json_keeps_types_order_and_repeated_names() {
    let field = |name: &str, value| (name.to_owned(), value);
    let document = Value::Document(vec![
        field("b", Value::Int32(1)),
        field("2", Value::Int64(5_000_000_000)),
        field("b", Value::Array(vec![Value::Null, Value::Bool(true)])),
    ]);
    for (value, expected) in [
        (document, r#"{"b": 1, "2": 5000000000, "b": [null, true]}"#),
        (Value::Double(5.0), "5.0"),
        (Value::Double(2184.5), "2184.5"),
        (Value::Double(f64::NAN), r#"{"$numberDouble":"NaN"}"#),
        (
            Value::Double(f64::NEG_INFINITY),
            r#"{"$numberDouble":"-Infinity"}"#,
        ),
        (
            Value::Decimal("1.50".to_owned()),
            r#"{"$numberDecimal":"1.50"}"#,
        ),
        (Value::Text("a\"b".to_owned()), r#""a\"b""#),
        (
            Value::TimestampTz(datetime!(2026-02-04 09:30:00.5 UTC)),
            r#"{"$date":"2026-02-04T09:30:00.5Z"}"#,
        ),
        (
            Value::TimestampTz(datetime!(1969-12-31 23:59:59 UTC)),
            r#"{"$date":{"$numberLong":"-1000"}}"#,
        ),
        (
            Value::ObjectId([10; 12]),
            r#"{"$oid":"0a0a0a0a0a0a0a0a0a0a0a0a"}"#,
        ),
        (
            Value::Uuid(Uuid::from_bytes([1; 16])),
            r#"{"$binary":{"base64":"AQEBAQEBAQEBAQEBAQEBAQ==","subType":"04"}}"#,
        ),
    ] {
        assert_eq!(to_extended_json(&value), expected);
    }
}

#[test]
fn extended_json_names_the_types_that_only_mongodb_has() {
    for (value, expected) in [
        (tagged("minKey", ""), r#"{"$minKey":1}"#),
        (
            Value::Array(vec![tagged("function", "function")]),
            r#"["function"]"#,
        ),
        (
            tagged("timestamp", "7:1"),
            r#"{"$timestamp":{"t":7,"i":1}}"#,
        ),
        (
            tagged("regex", "/^a/i"),
            r#"{"$regularExpression":{"pattern":"^a","options":"i"}}"#,
        ),
    ] {
        assert_eq!(to_extended_json(&value), expected);
    }
}

#[test]
fn shell_text_reads_back_as_the_same_value() {
    let regex = tagged("regex", "/^a/i");
    for value in [
        Value::Null,
        Value::Int32(7),
        Value::Int64(7),
        Value::Double(7.),
        Value::Double(-0.),
        Value::Double(f64::INFINITY),
        Value::Decimal("1.10".to_owned()),
        Value::Text("it's \"so\"\n\u{1f600}".to_owned()),
        Value::TimestampTz(datetime!(2026-02-04 09:30:00.5 UTC)),
        Value::ObjectId([10; 12]),
        Value::Uuid(Uuid::from_bytes([1; 16])),
        Value::Bytes(vec![0, 255]),
        tagged("timestamp", "7:1"),
        tagged("minKey", ""),
        Value::Array(vec![Value::Int32(1), regex]),
        Value::Document(vec![("a b".to_owned(), Value::Document(vec![]))]),
    ] {
        let text = to_shell_text(&value).unwrap();
        let read = from_shell_text(&text).unwrap();
        assert_eq!(to_extended_json(&read), to_extended_json(&value), "{text}");
    }
}

#[test]
fn only_one_value_is_read() {
    for (typed, character) in [("", 1), ("{ é: 1 } x", 10), ("db.dropDatabase()", 1)] {
        assert_eq!(
            from_shell_text(typed),
            Err(ValueError::NotAValue(character))
        );
    }
}
