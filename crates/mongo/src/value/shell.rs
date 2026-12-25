use std::fmt::{self, Display, Formatter};

use base64::{Engine, engine::general_purpose::STANDARD};
use datawicket_core::value::Value;
use mongodb::bson::{
    Binary, Bson, DateTime, DbPointer, Document, JavaScriptCodeWithScope, RawBsonRef, RawDocument,
    raw::RawBson, spec::BinarySubtype,
};
use time::format_description::well_known::Rfc3339;
use uuid::Uuid;

use super::{ValueError, decode, to_bson, to_value};

/// How far from 1970 a JavaScript date reaches, in milliseconds.
const LAST_SHELL_DATE: u64 = 8_640_000_000_000_000;

/// The value as it would be typed into mongosh. It has nothing for the long deprecated
/// `undefined` and `DBPointer`, so those come out as the old `mongo` shell wrote them.
pub fn to_shell_text(value: &Value) -> Result<String, ValueError> {
    let bson = to_bson(value)?;
    check_can_be_written(&bson)?;
    Ok(Shell(&bson).to_string())
}

/// A field's name as it would be typed before a colon: `total`, or `"shipping.method"`.
pub fn field_name_text(name: &str) -> String {
    FieldName(name).to_string()
}

/// To look at, not to run: the shell would put some fields in another order.
pub(crate) fn shown(document: &RawDocument) -> Result<String, ValueError> {
    let bson = to_bson(&to_value(RawBsonRef::Document(document))?)?;
    Ok(Shell(&bson).to_string())
}

fn check_can_be_written(bson: &Bson) -> Result<(), ValueError> {
    if let Bson::DateTime(date) = bson
        && date.timestamp_millis().unsigned_abs() > LAST_SHELL_DATE
    {
        return Err(ValueError::NoShellDate);
    }
    if let Bson::Array(items) = bson {
        return items.iter().try_for_each(check_can_be_written);
    }
    if let Bson::Document(fields)
    | Bson::JavaScriptCodeWithScope(JavaScriptCodeWithScope { scope: fields, .. }) = bson
    {
        if !object_keeps_order(fields) {
            return Err(ValueError::NoShellOrder);
        }
        return fields.values().try_for_each(check_can_be_written);
    }
    Ok(())
}

struct Shell<'a>(&'a Bson);

impl Display for Shell<'_> {
    fn fmt(&self, out: &mut Formatter<'_>) -> fmt::Result {
        match self.0 {
            Bson::Null => write!(out, "null"),
            Bson::Undefined => write!(out, "undefined"),
            Bson::Boolean(value) => write!(out, "{value}"),
            Bson::Int32(value) => write!(out, "{value}"),
            Bson::Int64(value) => write!(out, "NumberLong(\"{value}\")"),
            Bson::Double(value) => write_double(out, *value),
            Bson::Decimal128(value) => write!(out, "NumberDecimal(\"{value}\")"),
            Bson::String(text) => write!(out, "{}", quoted(text)),
            Bson::Binary(binary) => write_binary(out, binary),
            Bson::DateTime(date) => write_date(out, *date),
            Bson::ObjectId(id) => write!(out, "ObjectId(\"{id}\")"),
            Bson::Array(items) => write_array(out, items),
            Bson::Document(fields) => write_document(out, fields),
            Bson::RegularExpression(regex) => {
                let (pattern, options) = (
                    quoted(regex.pattern.as_str()),
                    quoted(regex.options.as_str()),
                );
                write!(out, "BSONRegExp({pattern}, {options})")
            }
            Bson::Timestamp(at) => {
                write!(out, "Timestamp({{ t: {}, i: {} }})", at.time, at.increment)
            }
            Bson::JavaScriptCode(code) => write!(out, "Code({})", quoted(code)),
            Bson::JavaScriptCodeWithScope(code) => {
                write!(out, "Code({}, ", quoted(&code.code))?;
                write_document(out, &code.scope)?;
                write!(out, ")")
            }
            Bson::Symbol(symbol) => write!(out, "BSONSymbol({})", quoted(symbol)),
            Bson::MinKey => write!(out, "MinKey()"),
            Bson::MaxKey => write!(out, "MaxKey()"),
            Bson::DbPointer(pointer) => write_db_pointer(out, pointer),
        }
    }
}

/// Names a collection or database in plain words. One that could pass for other words, or end the
/// quotes around it, is quoted.
pub(crate) fn plain_name(name: &str) -> String {
    let is_plain = |it: char| it.is_alphanumeric() || matches!(it, '_' | '.' | '-');
    match !name.is_empty() && name.chars().all(is_plain) {
        true => name.to_owned(),
        false => quoted(name).to_string(),
    }
}

pub(crate) fn quoted(text: &str) -> serde_json::Value {
    serde_json::Value::from(text)
}

fn write_double(out: &mut Formatter<'_>, value: f64) -> fmt::Result {
    match value {
        f64::INFINITY => write!(out, "Infinity"),
        f64::NEG_INFINITY => write!(out, "-Infinity"),
        // The shell would store a bare whole number as an int
        whole if whole.fract() == 0.0 => write!(out, "Double({whole:?})"),
        other => write!(out, "{other:?}"),
    }
}

fn write_binary(out: &mut Formatter<'_>, binary: &Binary) -> fmt::Result {
    match (binary.subtype, Uuid::from_slice(&binary.bytes)) {
        (BinarySubtype::Uuid, Ok(uuid)) => write!(out, "UUID(\"{uuid}\")"),
        (subtype, _) => write!(
            out,
            "BinData({}, \"{}\")",
            u8::from(subtype),
            STANDARD.encode(&binary.bytes)
        ),
    }
}

/// `ISODate` only reads years with four digits.
fn write_date(out: &mut Formatter<'_>, date: DateTime) -> fmt::Result {
    let milliseconds = date.timestamp_millis();
    match decode::utc(date).and_then(|date| date.format(&Rfc3339).ok()) {
        Some(text) => write!(out, "ISODate(\"{text}\")"),
        None => write!(out, "new Date({milliseconds})"),
    }
}

fn write_array(out: &mut Formatter<'_>, items: &[Bson]) -> fmt::Result {
    write!(out, "[")?;
    for (index, item) in items.iter().enumerate() {
        write!(out, "{}{}", if index == 0 { "" } else { ", " }, Shell(item))?;
    }
    write!(out, "]")
}

fn write_document(out: &mut Formatter<'_>, document: &Document) -> fmt::Result {
    if document.is_empty() {
        return write!(out, "{{}}");
    }
    for (index, (name, value)) in document.iter().enumerate() {
        let before = if index == 0 { "{ " } else { ", " };
        write!(out, "{before}{}: {}", FieldName(name), Shell(value))?;
    }
    write!(out, " }}")
}

/// JavaScript objects list names that are whole numbers first, in number order. A `Map` keeps
/// any order, but mongosh stores one as an empty document when it is the whole document.
fn object_keeps_order(document: &Document) -> bool {
    document.keys().map(|name| place(name)).is_sorted()
}

/// Whether an object lists this name before the ones that are not numbers.
pub(crate) fn is_listed_first(name: &str) -> bool {
    place(name) < u32::MAX
}

fn place(name: &str) -> u32 {
    let number = name.parse().ok();
    number
        .filter(|number: &u32| number.to_string() == name)
        .unwrap_or(u32::MAX)
}

struct FieldName<'a>(&'a str);

impl Display for FieldName<'_> {
    fn fmt(&self, out: &mut Formatter<'_>) -> fmt::Result {
        let bare = |character: char| character.is_ascii_alphanumeric() || "_$".contains(character);
        match self.0 {
            // Written plainly, this sets the object's prototype instead of a field
            "__proto__" => write!(out, "[\"__proto__\"]"),
            name if name.starts_with(|first: char| bare(first) && !first.is_ascii_digit())
                && name.chars().all(bare) =>
            {
                write!(out, "{name}")
            }
            name => write!(out, "{}", quoted(name)),
        }
    }
}

fn write_db_pointer(out: &mut Formatter<'_>, pointer: &DbPointer) -> fmt::Result {
    let raw = RawBson::DbPointer(pointer.clone());
    let pointer = raw.as_raw_bson_ref().as_db_pointer().ok_or(fmt::Error)?;
    let (namespace, id) = decode::db_pointer(pointer).ok_or(fmt::Error)?;
    write!(out, "DBPointer({}, ObjectId(\"{id}\"))", quoted(&namespace))
}
