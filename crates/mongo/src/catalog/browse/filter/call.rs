use std::collections::BTreeSet;

use mongodb::bson::{Binary, Bson, DateTime, Regex, Timestamp, oid::ObjectId, spec::BinarySubtype};
use uuid::Uuid;

/// `ObjectId(` or `new ObjectId(`.
#[derive(Clone, Copy)]
pub(super) struct Call<'a> {
    pub name: &'a str,
    pub is_new: bool,
}

const NAMES: [&str; 18] = [
    "BSONRegExp",
    "BSONSymbol",
    "BinData",
    "Decimal128",
    "Double",
    "ISODate",
    "Int32",
    "Long",
    "MaxKey",
    "MinKey",
    "NumberDecimal",
    "NumberInt",
    "NumberLong",
    "ObjectId",
    "RegExp",
    "Timestamp",
    "UUID",
    DATE,
];
const DATE: &str = "Date";
const REGEX_OPTIONS: &str = "ilmsux";

impl Call<'_> {
    /// Without `new`, `Date` ignores what it is given and says what time it is.
    pub(super) fn is_known(&self) -> bool {
        NAMES.contains(&self.name) && (self.name != DATE || self.is_new)
    }
}

/// The value that the shell would make. `None` when it would not, or would make one up, such as
/// a new id or the time now.
pub(super) fn literal(call: Call<'_>, arguments: &[Bson]) -> Option<Bson> {
    Some(match (call.name, arguments) {
        ("ObjectId", [Bson::String(id)]) => Bson::ObjectId(ObjectId::parse_str(id).ok()?),
        ("ISODate", [Bson::String(text)]) => Bson::DateTime(date(text, "Z")?),
        // Without a zone this is the local time, which is not the same for everyone
        (DATE, [Bson::String(text)]) => Bson::DateTime(date(text, "")?),
        (DATE, [milliseconds]) => {
            Bson::DateTime(DateTime::from_millis(whole_number(milliseconds)?))
        }
        ("NumberLong" | "Long", [number]) => Bson::Int64(whole_number(number)?),
        ("NumberInt" | "Int32", [number]) => Bson::Int32(whole_number(number)?.try_into().ok()?),
        ("NumberDecimal" | "Decimal128", [Bson::String(text)]) => decimal(text)?,
        ("NumberDecimal" | "Decimal128", [Bson::Int32(number)]) => decimal(&number.to_string())?,
        ("Double", [number]) => Bson::Double(double(number)?),
        ("UUID", [Bson::String(text)]) => {
            let bytes = Uuid::parse_str(text).ok()?.as_bytes().to_vec();
            let subtype = BinarySubtype::Uuid;
            Bson::Binary(Binary { subtype, bytes })
        }
        ("BinData", [Bson::Int32(subtype), Bson::String(base64)]) => {
            let subtype = BinarySubtype::from(u8::try_from(*subtype).ok()?);
            Bson::Binary(Binary::from_base64(base64, subtype).ok()?)
        }
        ("Timestamp", [Bson::Document(parts)]) if parts.len() == 2 => Bson::Timestamp(Timestamp {
            time: part(parts.get("t")?)?,
            increment: part(parts.get("i")?)?,
        }),
        ("Timestamp", [time, increment]) => Bson::Timestamp(Timestamp {
            time: part(time)?,
            increment: part(increment)?,
        }),
        ("BSONRegExp" | "RegExp", [Bson::String(pattern)]) => regex(pattern, "")?,
        ("BSONRegExp" | "RegExp", [Bson::String(pattern), Bson::String(options)]) => {
            regex(pattern, options)?
        }
        ("BSONSymbol", [Bson::String(text)]) => Bson::Symbol(text.clone()),
        ("MinKey", []) => Bson::MinKey,
        ("MaxKey", []) => Bson::MaxKey,
        _ => return None,
    })
}

/// A day on its own starts in UTC. Otherwise `zone` is for a time that names none.
fn date(text: &str, zone: &str) -> Option<DateTime> {
    let full = match text.split_once(['T', ' ']) {
        None => format!("{text}T00:00:00Z"),
        Some((day, time)) if time.contains(['Z', 'z', '+', '-']) => format!("{day}T{time}"),
        Some((day, time)) => format!("{day}T{time}{zone}"),
    };
    DateTime::parse_rfc3339_str(full).ok()
}

fn whole_number(number: &Bson) -> Option<i64> {
    let whole = number.as_i64().or(number.as_i32().map(i64::from));
    whole.or_else(|| number.as_str()?.parse().ok())
}

fn part(number: &Bson) -> Option<u32> {
    whole_number(number)?.try_into().ok()
}

fn double(number: &Bson) -> Option<f64> {
    let double = number.as_f64().or(number.as_i32().map(f64::from));
    double.or_else(|| number.as_i64()?.to_string().parse().ok())
}

/// The driver reads text without any digits as zero.
fn decimal(text: &str) -> Option<Bson> {
    let has_digits = text.contains(|character: char| character.is_ascii_alphanumeric());
    has_digits.then(|| text.parse().ok().map(Bson::Decimal128))?
}

pub(super) fn regex(pattern: &str, options: &str) -> Option<Bson> {
    let sorted: BTreeSet<_> = options.chars().collect();
    let is_known = sorted.len() == options.len()
        && sorted.iter().all(|option| REGEX_OPTIONS.contains(*option));
    is_known.then_some(())?;
    Some(Bson::RegularExpression(Regex {
        pattern: pattern.try_into().ok()?,
        options: String::from_iter(sorted).try_into().ok()?,
    }))
}
