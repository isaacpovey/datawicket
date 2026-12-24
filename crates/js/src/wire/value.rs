use datawicket_core::value::Value;
use time::{Date, OffsetDateTime, PrimitiveDateTime, Time, UtcOffset};
use uuid::Uuid;

use super::{Broken, Decoder, Encoder};

pub(crate) mod tag {
    pub const NULL: u8 = 0;
    pub const BOOL: u8 = 1;
    pub const INT32: u8 = 2;
    pub const INT64: u8 = 3;
    pub const DOUBLE: u8 = 4;
    pub const DECIMAL: u8 = 5;
    pub const TEXT: u8 = 6;
    pub const BYTES: u8 = 7;
    pub const UUID: u8 = 8;
    pub const DATE: u8 = 9;
    pub const TIME: u8 = 10;
    pub const TIMESTAMP: u8 = 11;
    pub const TIMESTAMP_TZ: u8 = 12;
    pub const JSON: u8 = 13;
    pub const OBJECT_ID: u8 = 14;
    pub const ARRAY: u8 = 15;
    pub const DOCUMENT: u8 = 16;
    pub const TAGGED: u8 = 17;
}

impl Encoder {
    pub fn value(&mut self, value: &Value) {
        match value {
            Value::Null => self.byte(tag::NULL),
            Value::Bool(flag) => self.tagged(tag::BOOL, &[u8::from(*flag)]),
            Value::Int32(number) => self.tagged(tag::INT32, &number.to_le_bytes()),
            Value::Int64(number) => self.tagged(tag::INT64, &number.to_le_bytes()),
            Value::Double(number) => self.tagged(tag::DOUBLE, &number.to_le_bytes()),
            Value::Decimal(text) => self.tagged_text(tag::DECIMAL, text),
            Value::Text(text) => self.tagged_text(tag::TEXT, text),
            Value::Json(text) => self.tagged_text(tag::JSON, text),
            Value::Bytes(bytes) => {
                self.byte(tag::BYTES);
                self.bytes(bytes);
            }
            Value::Uuid(uuid) => self.tagged(tag::UUID, uuid.as_bytes()),
            Value::ObjectId(id) => self.tagged(tag::OBJECT_ID, id),
            Value::Date(date) => {
                self.byte(tag::DATE);
                self.date(*date);
            }
            Value::Time(time) => {
                self.byte(tag::TIME);
                self.time(*time);
            }
            Value::Timestamp(timestamp) => {
                self.byte(tag::TIMESTAMP);
                self.date(timestamp.date());
                self.time(timestamp.time());
            }
            Value::TimestampTz(timestamp) => {
                self.byte(tag::TIMESTAMP_TZ);
                self.date(timestamp.date());
                self.time(timestamp.time());
                self.raw(&timestamp.offset().whole_seconds().to_le_bytes());
            }
            Value::Array(items) => {
                self.byte(tag::ARRAY);
                self.list(items, Self::value);
            }
            Value::Document(fields) => {
                self.byte(tag::DOCUMENT);
                self.list(fields, |to, (name, field)| {
                    to.text(name);
                    to.value(field);
                });
            }
            Value::Tagged { type_name, text } => {
                self.tagged_text(tag::TAGGED, type_name);
                self.text(text);
            }
        }
    }

    fn tagged(&mut self, tag: u8, content: &[u8]) {
        self.byte(tag);
        self.raw(content);
    }

    fn tagged_text(&mut self, tag: u8, text: &str) {
        self.byte(tag);
        self.text(text);
    }

    fn date(&mut self, date: Date) {
        self.raw(&date.to_julian_day().to_le_bytes());
    }

    fn time(&mut self, time: Time) {
        let (hour, minute, second, nanosecond) = time.as_hms_nano();
        self.raw(&[hour, minute, second]);
        self.raw(&nanosecond.to_le_bytes());
    }
}

impl Decoder<'_> {
    pub fn value(&mut self) -> Result<Value, Broken> {
        Ok(match self.byte()? {
            tag::NULL => Value::Null,
            tag::BOOL => Value::Bool(self.flag()?),
            tag::INT32 => Value::Int32(i32::from_le_bytes(self.raw()?)),
            tag::INT64 => Value::Int64(i64::from_le_bytes(self.raw()?)),
            tag::DOUBLE => Value::Double(f64::from_le_bytes(self.raw()?)),
            tag::DECIMAL => Value::Decimal(self.text()?),
            tag::TEXT => Value::Text(self.text()?),
            tag::JSON => Value::Json(self.text()?),
            tag::BYTES => Value::Bytes(self.bytes()?),
            tag::UUID => Value::Uuid(Uuid::from_bytes(self.raw()?)),
            tag::OBJECT_ID => Value::ObjectId(self.raw()?),
            tag::DATE => Value::Date(self.date()?),
            tag::TIME => Value::Time(self.time()?),
            tag::TIMESTAMP => Value::Timestamp(PrimitiveDateTime::new(self.date()?, self.time()?)),
            tag::TIMESTAMP_TZ => Value::TimestampTz(self.timestamp_tz()?),
            tag::ARRAY => Value::Array(self.nested(|from| from.list(Self::value))?),
            tag::DOCUMENT => {
                let field = |from: &mut Self| Ok((from.text()?, from.value()?));
                Value::Document(self.nested(|from| from.list(field))?)
            }
            tag::TAGGED => Value::Tagged {
                type_name: self.text()?,
                text: self.text()?,
            },
            _ => return Err(Broken),
        })
    }

    fn date(&mut self) -> Result<Date, Broken> {
        Date::from_julian_day(i32::from_le_bytes(self.raw()?)).or(Err(Broken))
    }

    fn time(&mut self) -> Result<Time, Broken> {
        let [hour, minute, second] = self.raw()?;
        let nanosecond = u32::from_le_bytes(self.raw()?);
        Time::from_hms_nano(hour, minute, second, nanosecond).or(Err(Broken))
    }

    fn timestamp_tz(&mut self) -> Result<OffsetDateTime, Broken> {
        let (date, time) = (self.date()?, self.time()?);
        let offset = i32::from_le_bytes(self.raw()?);
        let offset = UtcOffset::from_whole_seconds(offset).or(Err(Broken))?;
        Ok(OffsetDateTime::new_in_offset(date, time, offset))
    }
}

#[cfg(test)]
mod tests {
    use datawicket_core::value::Value;
    use time::{Date, OffsetDateTime, PrimitiveDateTime, Time, UtcOffset};
    use uuid::Uuid;

    use crate::wire::{FromChild, Room, decode, frame};

    fn sent(value: Value) -> Value {
        let message = frame(&FromChild::Result { label: 0..0, value });
        let room = Room {
            bytes: usize::MAX,
            levels: 2,
        };
        let content = &message[crate::wire::LENGTH_BYTES..];
        let Ok(FromChild::Result { value, .. }) = decode(content, room) else {
            panic!("expected the same message");
        };
        value
    }

    #[test]
    fn values_arrive_as_they_were_sent() {
        let text = || "a\0\u{1f600}".to_owned();
        let utc = OffsetDateTime::from_unix_timestamp_nanos(-1).unwrap();
        let moment = utc.to_offset(UtcOffset::from_hms(-3, -30, -15).unwrap());
        let simple = vec![
            Value::Null,
            Value::Bool(true),
            Value::Int32(i32::MIN),
            Value::Int64(i64::MIN),
            Value::Double(f64::NEG_INFINITY),
            Value::Decimal("1.10".to_owned()),
            Value::Text(text()),
            Value::Json("{}".to_owned()),
            Value::Bytes(vec![0, 255]),
            Value::Uuid(Uuid::from_u128(1)),
            Value::ObjectId([7; 12]),
            Value::Date(Date::MIN),
            Value::Time(Time::MAX),
            Value::Timestamp(PrimitiveDateTime::MAX),
            Value::TimestampTz(moment),
            Value::Tagged {
                type_name: "type".to_owned(),
                text: text(),
            },
        ];
        let fields = vec![(text(), Value::Array(simple)), (text(), Value::Null)];
        let value = Value::Document(fields);
        assert_eq!(sent(value.clone()), value);
    }

    #[test]
    fn a_moment_keeps_its_offset() {
        let east = UtcOffset::from_hms(3, 30, 15).unwrap();
        for moment in [
            OffsetDateTime::UNIX_EPOCH.to_offset(east),
            // Outside the calendar in UTC
            PrimitiveDateTime::MIN.assume_offset(east),
            PrimitiveDateTime::MAX.assume_offset(-east),
        ] {
            let Value::TimestampTz(arrived) = sent(Value::TimestampTz(moment)) else {
                panic!("expected a moment");
            };
            assert_eq!(arrived, moment);
            // Moments are equal whatever their offset
            assert_eq!(arrived.offset(), moment.offset());
        }
    }

    /// The memory of a message is counted by what its lists hold, so they must hold no more.
    #[test]
    fn a_list_takes_no_more_memory_than_its_items() {
        for length in [1, 3, 5] {
            let items = vec![Value::Null; length];
            let fields = vec![(String::new(), Value::Null); length];
            let Value::Array(items) = sent(Value::Array(items)) else {
                panic!("expected a list");
            };
            let Value::Document(fields) = sent(Value::Document(fields)) else {
                panic!("expected a document");
            };
            assert_eq!([items.capacity(), fields.capacity()], [length; 2]);
        }
    }

    #[test]
    fn numbers_keep_every_bit() {
        for number in [-0.0, f64::NAN, -f64::NAN] {
            let Value::Double(arrived) = sent(Value::Double(number)) else {
                panic!("expected a number");
            };
            assert_eq!(arrived.to_bits(), number.to_bits());
        }
    }
}
