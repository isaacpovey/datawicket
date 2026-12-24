use base64::{Engine, engine::general_purpose::STANDARD};
use datawicket_core::value::Value;
use mongodb::bson::{
    Binary, Bson, DateTime, Decimal128, Document, JavaScriptCodeWithScope, RawArray, RawBsonRef,
    RawDocument, RawDocumentBuf, Regex, Timestamp, oid::ObjectId, raw::cstr, spec::BinarySubtype,
};
use percent_encoding::percent_decode_str;
use time::OffsetDateTime;

use super::{Depth, ValueError, tag};

/// A value of a type that only MongoDB has.
#[derive(Clone, Copy)]
struct Tagged<'a> {
    type_name: &'a str,
    text: &'a str,
}

impl Depth {
    pub(super) fn encode(self, value: &Value) -> Result<Bson, ValueError> {
        Ok(match value {
            Value::Null => Bson::Null,
            Value::Bool(value) => Bson::Boolean(*value),
            Value::Int32(value) => Bson::Int32(*value),
            Value::Int64(value) => Bson::Int64(*value),
            Value::Double(value) => Bson::Double(*value),
            Value::Decimal(text) => decimal(text).ok_or_else(|| invalid(tag::DECIMAL))?,
            Value::Text(text) => Bson::String(text.clone()),
            Value::Bytes(bytes) => binary(BinarySubtype::Generic, bytes.clone()),
            Value::Uuid(uuid) => binary(BinarySubtype::Uuid, uuid.as_bytes().to_vec()),
            Value::TimestampTz(date) => Bson::DateTime(date_time(*date)?),
            Value::ObjectId(id) => Bson::ObjectId(ObjectId::from_bytes(*id)),
            Value::Array(items) => Bson::Array(self.encode_array(items)?),
            Value::Document(fields) => Bson::Document(self.encode_document(fields)?),
            Value::Tagged { type_name, text } => self.encode_tagged(Tagged { type_name, text })?,
            Value::Date(_) => return Err(ValueError::NoBsonType("date without a time")),
            Value::Time(_) => return Err(ValueError::NoBsonType("time")),
            Value::Timestamp(_) => return Err(ValueError::NoBsonType("date without a time zone")),
            Value::Json(_) => return Err(ValueError::NoBsonType("JSON text")),
        })
    }

    fn encode_array(self, items: &[Value]) -> Result<Vec<Bson>, ValueError> {
        let inside = self.deeper()?;
        items.iter().map(|item| inside.encode(item)).collect()
    }

    fn encode_document(self, fields: &[(String, Value)]) -> Result<Document, ValueError> {
        let inside = self.deeper()?;
        let mut document = Document::new();
        for (name, value) in fields {
            if document.insert(name, inside.encode(value)?).is_some() {
                return Err(ValueError::RepeatedField);
            }
        }
        Ok(document)
    }

    fn encode_tagged(self, tagged: Tagged<'_>) -> Result<Bson, ValueError> {
        let Tagged { type_name, text } = tagged;
        match type_name {
            tag::REGEX => regex(text),
            tag::TIMESTAMP => timestamp(text),
            tag::CODE => Some(Bson::JavaScriptCode(text.to_owned())),
            tag::CODE_WITH_SCOPE => return self.encode_code_with_scope(text),
            tag::SYMBOL => Some(Bson::Symbol(text.to_owned())),
            tag::MIN_KEY => Some(Bson::MinKey),
            tag::MAX_KEY => Some(Bson::MaxKey),
            tag::UNDEFINED => Some(Bson::Undefined),
            tag::DB_POINTER => db_pointer(text),
            tag::BINARY => tagged_binary(text),
            tag::DATE => text
                .parse()
                .map(DateTime::from_millis)
                .map(Bson::DateTime)
                .ok(),
            tag::DECIMAL => decimal_bytes(text),
            tag::SCRIPT_REGEX => script_regex(text),
            tag::DOUBLE => text.parse().map(Bson::Double).ok(),
            _ => None,
        }
        .ok_or_else(|| invalid(type_name))
    }

    fn encode_code_with_scope(self, text: &str) -> Result<Bson, ValueError> {
        let malformed = || invalid(tag::CODE_WITH_SCOPE);
        let (scope, code) = text.split_once(':').ok_or_else(malformed)?;
        let scope = STANDARD.decode(scope).or(Err(malformed()))?;
        let scope = RawDocument::from_bytes(&scope).or(Err(malformed()))?;
        Ok(Bson::JavaScriptCodeWithScope(JavaScriptCodeWithScope {
            code: code.to_owned(),
            scope: self.copy_document(scope)?,
        }))
    }

    /// The driver's own conversion copies everything below each level before it goes deeper, so
    /// nesting would multiply the memory a large value takes. It also sorts regex options.
    fn copy(self, value: RawBsonRef<'_>) -> Result<Bson, ValueError> {
        if let Some(document) = value.as_document() {
            return self.copy_document(document).map(Bson::Document);
        }
        if let Some(array) = value.as_array() {
            return self.copy_array(array).map(Bson::Array);
        }
        if let Some(code) = value.as_javascript_with_scope() {
            return Ok(Bson::JavaScriptCodeWithScope(JavaScriptCodeWithScope {
                code: code.code.to_owned(),
                scope: self.copy_document(code.scope)?,
            }));
        }
        if let Some(regex) = value.as_regex() {
            return Ok(Bson::RegularExpression(Regex {
                pattern: regex.pattern.to_owned(),
                options: regex.options.to_owned(),
            }));
        }
        value.try_into().or(Err(ValueError::Malformed))
    }

    fn copy_array(self, array: &RawArray) -> Result<Vec<Bson>, ValueError> {
        let inside = self.deeper()?;
        array
            .into_iter()
            .map(|item| inside.copy(item.or(Err(ValueError::Malformed))?))
            .collect()
    }

    fn copy_document(self, raw: &RawDocument) -> Result<Document, ValueError> {
        let inside = self.deeper()?;
        let mut document = Document::new();
        for field in raw {
            let (name, value) = field.or(Err(ValueError::Malformed))?;
            if document
                .insert(name.as_str(), inside.copy(value)?)
                .is_some()
            {
                return Err(ValueError::RepeatedField);
            }
        }
        Ok(document)
    }
}

fn invalid(type_name: &str) -> ValueError {
    ValueError::InvalidText(type_name.to_owned())
}

fn binary(subtype: BinarySubtype, bytes: Vec<u8>) -> Bson {
    Bson::Binary(Binary { subtype, bytes })
}

/// The driver reads text without any digits, such as an emptied cell, as zero.
fn decimal(text: &str) -> Option<Bson> {
    let coefficient = text.split(['e', 'E']).next()?;
    coefficient
        .contains(|character: char| character.is_ascii_alphanumeric())
        .then(|| text.parse().map(Bson::Decimal128).ok())?
}

fn decimal_bytes(text: &str) -> Option<Bson> {
    let bytes = STANDARD.decode(text).ok()?.try_into().ok()?;
    Some(Bson::Decimal128(Decimal128::from_bytes(bytes)))
}

fn date_time(date: OffsetDateTime) -> Result<DateTime, ValueError> {
    let nanoseconds = date.unix_timestamp_nanos();
    if nanoseconds % 1_000_000 != 0 {
        return Err(ValueError::TooPrecise);
    }
    i64::try_from(nanoseconds / 1_000_000)
        .map(DateTime::from_millis)
        .or(Err(invalid(tag::DATE)))
}

fn regex(text: &str) -> Option<Bson> {
    let (pattern, options) = text.strip_prefix('/')?.rsplit_once('/')?;
    let options = percent_decode_str(options).decode_utf8().ok()?;
    Some(Bson::RegularExpression(Regex {
        pattern: pattern.try_into().ok()?,
        options: options.as_ref().try_into().ok()?,
    }))
}

/// Other flags, such as `g`, mean nothing to the server.
fn script_regex(text: &str) -> Option<Bson> {
    let (_, flags) = text.rsplit_once('/')?;
    let is_known = flags.chars().all(|flag| "imsu".contains(flag));
    is_known.then(|| regex(text))?
}

fn timestamp(text: &str) -> Option<Bson> {
    let (time, increment) = text.split_once(':')?;
    Some(Bson::Timestamp(Timestamp {
        time: time.parse().ok()?,
        increment: increment.parse().ok()?,
    }))
}

fn tagged_binary(text: &str) -> Option<Bson> {
    let (subtype, bytes) = text.split_once(':')?;
    let subtype = u8::from_str_radix(subtype, 16).ok()?;
    Some(binary(subtype.into(), STANDARD.decode(bytes).ok()?))
}

/// The driver has no way to make a pointer, so this reads one from the bytes of a document
/// that holds nothing else.
fn db_pointer(text: &str) -> Option<Bson> {
    let (namespace, id) = text.rsplit_once(':')?;
    let id = ObjectId::parse_str(id).ok()?;
    let namespace_length = i32::try_from(namespace.len() + 1).ok()?;
    let element = [
        &[0x0C, 0][..],
        &namespace_length.to_le_bytes(),
        namespace.as_bytes(),
        &[0],
        &id.bytes(),
        &[0],
    ]
    .concat();
    let length = i32::try_from(element.len() + 4).ok()?;
    let holder = RawDocumentBuf::from_bytes([&length.to_le_bytes()[..], &element].concat()).ok()?;
    holder.get(cstr!("")).ok()??.try_into().ok()
}
