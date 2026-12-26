use datawicket_core::value::Value;
use time::{
    Date, OffsetDateTime, PrimitiveDateTime, Time, format_description::BorrowedFormatItem,
    macros::format_description,
};
use tokio_postgres::types::{Kind, Type};
use uuid::Uuid;

pub(crate) const DATE: &[BorrowedFormatItem<'_>] = format_description!("[year]-[month]-[day]");
pub(crate) const TIME: &[BorrowedFormatItem<'_>] =
    format_description!("[hour]:[minute]:[second][optional [.[subsecond]]]");
pub(crate) const TIMESTAMP: &[BorrowedFormatItem<'_>] =
    format_description!("[year]-[month]-[day] [hour]:[minute]:[second][optional [.[subsecond]]]");
pub(crate) const TIMESTAMP_TZ: &[BorrowedFormatItem<'_>] = format_description!(
    "[year]-[month]-[day] [hour]:[minute]:[second][optional [.[subsecond]]][offset_hour sign:mandatory][optional [:[offset_minute][optional [:[offset_second]]]]]"
);

/// Postgres's own `MAXDIM`.
const MAX_ARRAY_DEPTH: usize = 6;

pub(crate) fn type_name(ty: &Type) -> String {
    if let Kind::Array(element) = ty.kind()
        && ty.name().starts_with('_')
    {
        return format!("{}[]", type_name(element));
    }
    ty.name().to_owned()
}

/// Reads the server's text form. Anything that has no exact `Value`, such as an
/// `infinity` date, keeps that text.
pub(crate) fn decode(ty: &Type, text: &str) -> Value {
    exact(ty, text).unwrap_or_else(|| Value::Tagged {
        type_name: type_name(ty),
        text: text.to_owned(),
    })
}

fn exact(ty: &Type, text: &str) -> Option<Value> {
    match *ty {
        Type::BOOL => match text {
            "t" => Some(Value::Bool(true)),
            "f" => Some(Value::Bool(false)),
            _ => None,
        },
        Type::INT2 | Type::INT4 => text.parse().ok().map(Value::Int32),
        Type::INT8 | Type::OID | Type::XID | Type::CID | Type::XID8 => {
            text.parse().ok().map(Value::Int64)
        }
        // Not through `f32`: widened, 0.1 becomes 0.10000000149011612. The server reads the short
        // text back as the same `float4`.
        Type::FLOAT4 | Type::FLOAT8 => text.parse().ok().map(Value::Double),
        Type::NUMERIC => Some(Value::Decimal(text.to_owned())),
        Type::TEXT | Type::VARCHAR | Type::BPCHAR | Type::NAME | Type::CHAR => {
            Some(Value::Text(text.to_owned()))
        }
        Type::JSON | Type::JSONB => Some(Value::Json(text.to_owned())),
        Type::BYTEA => bytes(text).map(Value::Bytes),
        Type::UUID => Uuid::try_parse(text).ok().map(Value::Uuid),
        Type::DATE => Date::parse(text, DATE).ok().map(Value::Date),
        Type::TIME => Time::parse(text, TIME).ok().map(Value::Time),
        Type::TIMESTAMP => PrimitiveDateTime::parse(text, TIMESTAMP)
            .ok()
            .map(Value::Timestamp),
        Type::TIMESTAMPTZ => OffsetDateTime::parse(text, TIMESTAMP_TZ)
            .ok()
            .map(Value::TimestampTz),
        _ => by_kind(ty, text),
    }
}

fn by_kind(ty: &Type, text: &str) -> Option<Value> {
    if let Kind::Array(element) = ty.kind() {
        return array(element, text);
    }
    if let Kind::Domain(base) = ty.kind() {
        return exact(base, text);
    }
    (matches!(ty.kind(), Kind::Enum(_)) || is_citext(ty)).then(|| Value::Text(text.to_owned()))
}

fn is_citext(ty: &Type) -> bool {
    ty.name() == "citext"
}

fn bytes(text: &str) -> Option<Vec<u8>> {
    text.strip_prefix("\\x")?
        .as_bytes()
        .chunks(2)
        .map(|pair| u8::from_str_radix(str::from_utf8(pair).ok()?, 16).ok())
        .collect()
}

fn array(element: &Type, text: &str) -> Option<Value> {
    let mut parser = ArrayParser {
        rest: text,
        element,
        delimiter: delimiter(element)?,
    };
    let value = parser.list(MAX_ARRAY_DEPTH)?;
    parser.rest.is_empty().then_some(value)
}

/// Extensions choose their own delimiter and the driver does not say which, so
/// arrays of their types are not taken apart.
fn delimiter(element: &Type) -> Option<char> {
    if let Kind::Domain(base) = element.kind() {
        return delimiter(base);
    }
    let from_extension = *element.kind() == Kind::Simple && Type::from_oid(element.oid()).is_none();
    match *element {
        Type::BOX => Some(';'),
        _ if from_extension && !is_citext(element) => None,
        _ => Some(','),
    }
}

struct ArrayParser<'a> {
    rest: &'a str,
    element: &'a Type,
    delimiter: char,
}

impl ArrayParser<'_> {
    fn list(&mut self, depth: usize) -> Option<Value> {
        let depth = depth.checked_sub(1)?;
        self.take('{').then_some(())?;
        if self.take('}') {
            return Some(Value::Array(vec![]));
        }
        let mut items = vec![self.item(depth)?];
        while self.take(self.delimiter) {
            items.push(self.item(depth)?);
        }
        self.take('}').then_some(Value::Array(items))
    }

    fn item(&mut self, depth: usize) -> Option<Value> {
        if self.rest.starts_with('{') {
            return self.list(depth);
        }
        if self.take('"') {
            return self.quoted().map(|text| decode(self.element, &text));
        }
        let (text, rest) = self.rest.split_at(self.rest.find([self.delimiter, '}'])?);
        self.rest = rest;
        Some(match text {
            "NULL" => Value::Null,
            _ => decode(self.element, text),
        })
    }

    fn quoted(&mut self) -> Option<String> {
        let mut text = String::new();
        let mut characters = self.rest.chars();
        loop {
            match characters.next()? {
                '"' => break,
                '\\' => text.push(characters.next()?),
                character => text.push(character),
            }
        }
        self.rest = characters.as_str();
        Some(text)
    }

    fn take(&mut self, expected: char) -> bool {
        match self.rest.strip_prefix(expected) {
            Some(rest) => {
                self.rest = rest;
                true
            }
            None => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(items: &[&str]) -> Value {
        Value::Array(
            items
                .iter()
                .map(|text| Value::Text((*text).to_owned()))
                .collect(),
        )
    }

    fn numbers(items: &[i32]) -> Value {
        Value::Array(items.iter().copied().map(Value::Int32).collect())
    }

    #[test]
    fn arrays_follow_the_quoting_postgres_writes() {
        for (ty, text, expected) in [
            (Type::TEXT_ARRAY, "{}", texts(&[])),
            (
                Type::TEXT_ARRAY,
                r#"{a,"b,c","NULL","}"}"#,
                texts(&["a", "b,c", "NULL", "}"]),
            ),
            (
                Type::TEXT_ARRAY,
                r#"{"say \"hi\"","a\\b"}"#,
                texts(&["say \"hi\"", "a\\b"]),
            ),
            (
                Type::INT4_ARRAY,
                "{1,NULL}",
                Value::Array(vec![Value::Int32(1), Value::Null]),
            ),
            (
                Type::INT4_ARRAY,
                "{{1,2},{3,4}}",
                Value::Array(vec![numbers(&[1, 2]), numbers(&[3, 4])]),
            ),
        ] {
            assert_eq!(decode(&ty, text), expected, "{text}");
        }
    }

    #[test]
    fn text_without_an_exact_value_is_kept() {
        for (ty, name, text) in [
            (Type::DATE, "date", "infinity"),
            (Type::DATE, "date", "10000-01-01"),
            (Type::DATE, "date", "0044-03-15 BC"),
            (Type::TIME, "time", "24:00:00"),
            (Type::TIMESTAMP, "timestamp", "-infinity"),
            (Type::TIMESTAMPTZ, "timestamptz", "294276-12-31 23:59:59+00"),
            (Type::INT4_ARRAY, "int4[]", "[0:1]={1,2}"),
            (Type::INT4_ARRAY, "int4[]", "{1,2"),
            (Type::INT4_ARRAY, "int4[]", "{{{{{{{1}}}}}}}"),
            (Type::XID8, "xid8", "18446744073709551615"),
            (Type::BYTEA, "bytea", "abc\\001"),
        ] {
            let expected = Value::Tagged {
                type_name: name.to_owned(),
                text: text.to_owned(),
            };
            assert_eq!(decode(&ty, text), expected);
        }
    }
}
