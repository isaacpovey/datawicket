use datawicket_core::value::Value::{self, Bytes, Decimal, Double, Int32, Int64, TimestampTz};
use time::OffsetDateTime;
use uuid::uuid;

use crate::support::{document, prints, run_with, text};

const ID: &str = "6750c1f8a1b2c3d4e5f60718";

fn id() -> Value {
    Value::ObjectId([
        0x67, 0x50, 0xc1, 0xf8, 0xa1, 0xb2, 0xc3, 0xd4, 0xe5, 0xf6, 0x07, 0x18,
    ])
}

fn at_milliseconds(milliseconds: i128) -> Value {
    TimestampTz(OffsetDateTime::from_unix_timestamp_nanos(milliseconds * 1_000_000).unwrap())
}

#[tokio::test]
async fn arguments_reach_the_host_exactly() {
    let uuid = uuid!("0193c5a1-7f3e-7a53-9d1c-5b2f8c3e4d10");
    let cases = [
        ("null", Value::Null),
        ("true", Value::Bool(true)),
        ("42", Int32(42)),
        ("2147483648", Double(2_147_483_648.0)),
        ("1.5", Double(1.5)),
        ("-0", Double(-0.0)),
        ("'żółć 🦆'", text("żółć 🦆")),
        ("'a\\0b'", text("a\0b")),
        ("9007199254740993n", Int64(9_007_199_254_740_993)),
        ("ObjectId('6750c1f8a1b2c3d4e5f60718')", id()),
        ("new ObjectId('6750C1F8A1B2C3D4E5F60718')", id()),
        ("NumberLong('9223372036854775807')", Int64(i64::MAX)),
        ("NumberLong(5)", Int64(5)),
        ("NumberDecimal('0.1000')", Decimal("0.1000".to_owned())),
        ("NumberDecimal('-1.5E+3')", Decimal("-1.5E+3".to_owned())),
        (
            "UUID('0193c5a1-7f3e-7a53-9d1c-5b2f8c3e4d10')",
            Value::Uuid(uuid),
        ),
        ("BinData(0, 'AAEC')", Bytes(vec![0, 1, 2])),
        (
            "new Date('2026-11-28T09:14:03.250Z')",
            at_milliseconds(1_795_857_243_250),
        ),
        ("new Date(-1)", at_milliseconds(-1)),
        (
            "/a\\/b/i",
            Value::Tagged {
                type_name: "RegExp".to_owned(),
                text: "/a\\/b/i".to_owned(),
            },
        ),
        ("Object.create(null)", Value::Document(Vec::new())),
        (
            "{ b: 1, a: [{}], ['__proto__']: 2 }",
            document(&[
                ("b", Int32(1)),
                ("a", Value::Array(vec![Value::Document(Vec::new())])),
                ("__proto__", Int32(2)),
            ]),
        ),
    ];
    for (source, expected) in cases {
        let shop = Default::default();
        let ended = run_with(&format!("shop.send({source})"), &shop).await;
        assert_eq!(ended.outcome, Ok(()), "{source}");
        assert_eq!(shop.arguments(), [expected], "{source}");
    }
}

#[tokio::test]
async fn values_come_back_as_they_were() {
    let cases = [
        "null",
        "[1, 1.5, 'a', false]",
        "{ a: { b: [] }, ['__proto__']: { c: 1 } }",
        "new Date(1500)",
        "ObjectId('6750c1f8a1b2c3d4e5f60718')",
        "NumberLong('5')",
        "{ a: [NumberLong('5')] }",
        "NumberLong('9223372036854775807')",
        "NumberLong('-9223372036854775808')",
        "NumberDecimal('0.10')",
        "UUID('0193c5a1-7f3e-7a53-9d1c-5b2f8c3e4d10')",
        "BinData(0, '')",
        "/a/g",
    ];
    for source in cases {
        let shop = Default::default();
        let ended = run_with(&format!("shop.echo(shop.echo({source}))"), &shop).await;
        assert_eq!(ended.outcome, Ok(()), "{source}");
        let [sent, returned] = &shop.arguments()[..] else {
            panic!("two calls expected for {source}");
        };
        assert_eq!(sent, returned, "{source}");
        assert_eq!(ended.values(), [sent], "{source}");
    }
}

#[tokio::test]
async fn an_integer_is_never_rounded() {
    let cases = [
        ("5", "object NumberLong(\"5\")"),
        (
            "9007199254740991",
            "object NumberLong(\"9007199254740991\")",
        ),
        (
            "9007199254740992",
            "object NumberLong(\"9007199254740992\")",
        ),
        (
            "9007199254740993",
            "object NumberLong(\"9007199254740993\")",
        ),
        (
            "-9223372036854775808",
            "object NumberLong(\"-9223372036854775808\")",
        ),
    ];
    for (digits, expected) in cases {
        let source = format!("const n = shop.integer('{digits}'); print(typeof n, n)");
        assert_eq!(prints(&source).await, [expected]);
    }
}

#[tokio::test]
async fn an_integer_counts_like_a_number() {
    let cases = [
        ("n + 1", "6"),
        ("n - 1.5", "3.5"),
        ("n * n", "25"),
        ("-n", "-5"),
        ("n < 6 && n > 4 && 5 >= n", "true"),
        ("n == 5", "true"),
        ("n === 5", "false"),
        ("Math.max(n, 3)", "5"),
        (
            "[n, shop.integer('-2')].sort((a, b) => a - b)[0]",
            "NumberLong(\"-2\")",
        ),
        ("`${n}` + n", "55"),
        ("shop.integer('9223372036854775807') > 1e18", "true"),
        ("typeof n.valueOf()", "number"),
    ];
    for (source, expected) in cases {
        let source = format!("const n = shop.integer('5'); print({source})");
        assert_eq!(prints(&source).await, [expected], "{source}");
    }
}

#[tokio::test]
async fn value_classes_behave_like_classes() {
    let cases = [
        (format!("ObjectId('{ID}') instanceof ObjectId"), "true"),
        (format!("new ObjectId('{ID}') instanceof ObjectId"), "true"),
        (format!("ObjectId('{ID}') instanceof UUID"), "false"),
        (format!("ObjectId('{ID}').toString()"), ID),
        (format!("`${{ObjectId('{ID}')}}`"), ID),
        (
            format!("JSON.stringify({{ a: ObjectId('{ID}') }})"),
            "{\"a\":\"6750c1f8a1b2c3d4e5f60718\"}",
        ),
        (format!("ObjectId('{ID}').equals(ObjectId('{ID}'))"), "true"),
        (format!("ObjectId('{ID}').equals('{ID}')"), "false"),
        (
            "NumberLong(5).equals(NumberDecimal('5'))".to_owned(),
            "false",
        ),
        ("NumberLong('12').toString()".to_owned(), "12"),
        ("NumberDecimal('1.50').toString()".to_owned(), "1.50"),
        ("BinData(0, 'AAEC').toString()".to_owned(), "AAEC"),
        ("ObjectId.name".to_owned(), "ObjectId"),
        (format!("ObjectId('{ID}').constructor === ObjectId"), "true"),
        (
            format!("ObjectId('{ID}')"),
            "ObjectId(\"6750c1f8a1b2c3d4e5f60718\")",
        ),
        ("[NumberLong('12')]".to_owned(), "[NumberLong(\"12\")]"),
        (
            "NumberDecimal('1.50')".to_owned(),
            "NumberDecimal(\"1.50\")",
        ),
        ("BinData(0, 'AAEC')".to_owned(), "BinData(0, \"AAEC\")"),
        (
            "UUID('0193C5A17F3E7A539D1C5B2F8C3E4D10')".to_owned(),
            "UUID(\"0193c5a1-7f3e-7a53-9d1c-5b2f8c3e4d10\")",
        ),
    ];
    for (source, expected) in cases {
        assert_eq!(
            prints(&format!("print({source})")).await,
            [expected],
            "{source}"
        );
    }
}

#[tokio::test]
async fn ids_without_arguments_are_new_each_time() {
    let cases = [
        ("ObjectId() instanceof ObjectId", "true"),
        ("new ObjectId() instanceof ObjectId", "true"),
        ("ObjectId().toString().length", "24"),
        ("ObjectId().equals(ObjectId())", "false"),
        (
            "Math.abs(parseInt(ObjectId().toString().slice(0, 8), 16) - Date.now() / 1000) < 60",
            "true",
        ),
        ("UUID() instanceof UUID", "true"),
        ("UUID().equals(UUID())", "false"),
    ];
    for (source, expected) in cases {
        assert_eq!(
            prints(&format!("print({source})")).await,
            [expected],
            "{source}"
        );
    }
}

#[tokio::test]
async fn value_classes_refuse_what_they_cannot_hold() {
    let refused = [
        "ObjectId('not an id')",
        "ObjectId('6750c1f8a1b2c3d4e5f6071')",
        "ObjectId('+750c1f8a1b2c3d4e5f60718')",
        "ObjectId('żżżżżżżżżżżż')",
        "ObjectId(12)",
        "ObjectId(undefined)",
        "ObjectId({}.missingId)",
        "new ObjectId({}.missingId)",
        "ObjectId(null)",
        "NumberLong('9223372036854775808')",
        "NumberLong(9007199254740992)",
        "NumberLong(1.5)",
        "NumberLong('1.5')",
        "NumberLong('')",
        "NumberDecimal('1.2.3')",
        "NumberDecimal('')",
        "NumberDecimal('.')",
        "NumberDecimal('1e')",
        "NumberDecimal('1; drop')",
        "UUID('nope')",
        "UUID(undefined)",
        "UUID({}.missingId)",
        "BinData(0, '!')",
        "BinData(5, 'AAEC')",
    ];
    for source in refused {
        let caught = format!("try {{ {source}; print('made') }} catch (e) {{ print(e.name) }}");
        assert_eq!(prints(&caught).await, ["TypeError"], "{source}");
    }
}

#[tokio::test]
async fn circular_and_deep_values_are_refused() {
    let nested = "let deep = {}; for (let i = 1; i < LEVELS; i++) deep = [deep];";
    let cases = [
        (
            "const a = {}; a.b = { a }; shop.send(a)".to_owned(),
            "a.b.a",
            false,
        ),
        (
            "const a = []; a[0] = a; shop.send(a)".to_owned(),
            "a[0]",
            false,
        ),
        (
            "const a = {}; shop.send({ a, b: a })".to_owned(),
            "shared",
            true,
        ),
        (
            format!("{}; shop.send(deep)", nested.replace("LEVELS", "100")),
            "100",
            true,
        ),
        (
            format!("{}; shop.send(deep)", nested.replace("LEVELS", "101")),
            "101",
            false,
        ),
        (
            format!("{}; shop.send(deep)", nested.replace("LEVELS", "100000")),
            "huge",
            false,
        ),
    ];
    for (source, what, is_sent) in cases {
        let shop = Default::default();
        let ended = run_with(&source, &shop).await;
        assert_eq!(ended.outcome.is_ok(), is_sent, "{what}");
        assert_eq!(shop.methods() == ["send"], is_sent, "{what}");
    }
}
