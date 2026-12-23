use base64::{Engine, engine::general_purpose::STANDARD};
use datawicket_core::value::Value;
use mongodb::bson::{
    DateTime, Decimal128, RawArray, RawBsonRef, RawDocument,
    oid::ObjectId,
    raw::{RawBinaryRef, RawDbPointerRef, RawDocumentBuf, RawRegexRef, cstr},
    spec::BinarySubtype,
};
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use time::OffsetDateTime;
use uuid::Uuid;

use super::{Depth, ValueError, tag};

impl Depth {
    pub(super) fn decode(self, bson: RawBsonRef<'_>) -> Result<Value, ValueError> {
        Ok(match bson {
            RawBsonRef::Null => Value::Null,
            RawBsonRef::Boolean(value) => Value::Bool(value),
            RawBsonRef::Int32(value) => Value::Int32(value),
            RawBsonRef::Int64(value) => Value::Int64(value),
            RawBsonRef::Double(value) => Value::Double(value),
            RawBsonRef::Decimal128(value) => decimal(value),
            RawBsonRef::String(value) => Value::Text(value.to_owned()),
            RawBsonRef::Binary(value) => binary(value),
            RawBsonRef::DateTime(value) => date(value),
            RawBsonRef::ObjectId(value) => Value::ObjectId(value.bytes()),
            RawBsonRef::Array(value) => Value::Array(self.decode_array(value)?),
            RawBsonRef::Document(value) => Value::Document(self.decode_document(value)?),
            RawBsonRef::RegularExpression(value) => tagged(tag::REGEX, regex(value)),
            RawBsonRef::Timestamp(value) => tagged(
                tag::TIMESTAMP,
                format!("{}:{}", value.time, value.increment),
            ),
            RawBsonRef::JavaScriptCode(value) => tagged(tag::CODE, value.to_owned()),
            RawBsonRef::JavaScriptCodeWithScope(value) => {
                self.check_document(value.scope)?;
                let scope = STANDARD.encode(value.scope.as_bytes());
                tagged(tag::CODE_WITH_SCOPE, format!("{scope}:{}", value.code))
            }
            RawBsonRef::Symbol(value) => tagged(tag::SYMBOL, value.to_owned()),
            RawBsonRef::MinKey => tagged(tag::MIN_KEY, tag::MIN_KEY.to_owned()),
            RawBsonRef::MaxKey => tagged(tag::MAX_KEY, tag::MAX_KEY.to_owned()),
            RawBsonRef::Undefined => tagged(tag::UNDEFINED, tag::UNDEFINED.to_owned()),
            RawBsonRef::DbPointer(value) => {
                let (namespace, id) = db_pointer(value).ok_or(ValueError::Malformed)?;
                tagged(tag::DB_POINTER, format!("{namespace}:{id}"))
            }
        })
    }

    fn decode_array(self, array: &RawArray) -> Result<Vec<Value>, ValueError> {
        let inside = self.deeper()?;
        array
            .into_iter()
            .map(|item| inside.decode(item.or(Err(ValueError::Malformed))?))
            .collect()
    }

    fn decode_document(self, document: &RawDocument) -> Result<Vec<(String, Value)>, ValueError> {
        let inside = self.deeper()?;
        document
            .into_iter()
            .map(|field| {
                let (name, value) = field.or(Err(ValueError::Malformed))?;
                Ok((name.as_str().to_owned(), inside.decode(value)?))
            })
            .collect()
    }

    /// A scope is shown as its bytes, so nothing else looks inside it.
    fn check_document(self, document: &RawDocument) -> Result<(), ValueError> {
        let inside = self.deeper()?;
        document.into_iter().try_for_each(|field| {
            let (_, value) = field.or(Err(ValueError::Malformed))?;
            inside.check(value)
        })
    }

    fn check(self, value: RawBsonRef<'_>) -> Result<(), ValueError> {
        if let Some(array) = value.as_array() {
            let inside = self.deeper()?;
            return array
                .into_iter()
                .try_for_each(|item| inside.check(item.or(Err(ValueError::Malformed))?));
        }
        let scope = value.as_javascript_with_scope().map(|code| code.scope);
        match value.as_document().or(scope) {
            Some(document) => self.check_document(document),
            None => Ok(()),
        }
    }
}

fn tagged(type_name: &str, text: String) -> Value {
    Value::Tagged {
        type_name: type_name.to_owned(),
        text,
    }
}

fn decimal(decimal: Decimal128) -> Value {
    let text = decimal.to_string();
    match text.parse::<Decimal128>() {
        Ok(parsed) if parsed == decimal => Value::Decimal(text),
        Ok(_) | Err(_) => tagged(tag::DECIMAL, STANDARD.encode(decimal.bytes())),
    }
}

fn binary(binary: RawBinaryRef<'_>) -> Value {
    match (binary.subtype, Uuid::from_slice(binary.bytes)) {
        (BinarySubtype::Generic, _) => Value::Bytes(binary.bytes.to_vec()),
        (BinarySubtype::Uuid, Ok(uuid)) => Value::Uuid(uuid),
        (subtype, _) => tagged(
            tag::BINARY,
            format!(
                "{:02x}:{}",
                u8::from(subtype),
                STANDARD.encode(binary.bytes)
            ),
        ),
    }
}

fn date(date: DateTime) -> Value {
    match utc(date) {
        Some(date) => Value::TimestampTz(date),
        None => tagged(tag::DATE, date.timestamp_millis().to_string()),
    }
}

/// `None` when the year does not fit. The driver's own conversion returns the nearest year.
pub(super) fn utc(date: DateTime) -> Option<OffsetDateTime> {
    let nanoseconds = i128::from(date.timestamp_millis()) * 1_000_000;
    OffsetDateTime::from_unix_timestamp_nanos(nanoseconds).ok()
}

/// The options are escaped so that the last slash always ends the pattern.
fn regex(regex: RawRegexRef<'_>) -> String {
    let options = utf8_percent_encode(regex.options.as_str(), NON_ALPHANUMERIC);
    format!("/{}/{options}", regex.pattern.as_str())
}

/// The driver keeps the parts of a pointer private, so they are read from the bytes of a
/// document that holds nothing else.
pub(super) fn db_pointer(pointer: RawDbPointerRef<'_>) -> Option<(String, ObjectId)> {
    let holder: RawDocumentBuf = [(cstr!(""), RawBsonRef::DbPointer(pointer))]
        .into_iter()
        .collect();
    // Document length, type, empty name, namespace length
    let [_, _, _, _, _, 0, _, _, _, _, namespace_and_id @ .., 0] = holder.as_bytes() else {
        return None;
    };
    let (namespace, id) = namespace_and_id.split_last_chunk::<12>()?;
    let namespace = String::from_utf8(namespace.strip_suffix(&[0])?.to_vec()).ok()?;
    Some((namespace, ObjectId::from_bytes(*id)))
}
