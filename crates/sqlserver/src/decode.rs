use datawicket_core::{engine::Column, value::Value};
use mssql_tds::{
    datatypes::{
        column_values::{
            ColumnValues, SqlDateTime, SqlDateTime2, SqlDateTimeOffset, SqlMoney, SqlTime,
        },
        sql_string::EncodingType,
        sql_vector::SqlVector,
        sqldatatypes::TdsDataType,
    },
    query::metadata::ColumnMetadata,
};
use time::{Date, Duration, OffsetDateTime, PrimitiveDateTime, Time, UtcOffset, macros::date};

/// Where `datetime` and `smalldatetime` start to count.
const EPOCH: Date = date!(1900 - 01 - 01);
const FIRST_DAY: Date = date!(0001 - 01 - 01);
/// `datetime` counts these.
const TICKS_PER_SECOND: u64 = 300;

pub(crate) fn column(metadata: &ColumnMetadata) -> Column {
    Column {
        name: metadata.column_name.clone(),
        type_name: type_name(metadata),
    }
}

#[expect(
    clippy::wildcard_enum_match_arm,
    reason = "the driver knows the names of all other types"
)]
fn type_name(metadata: &ColumnMetadata) -> String {
    let bytes = metadata.type_info.length;
    let name = match metadata.data_type {
        TdsDataType::IntN => match bytes {
            1 => "tinyint",
            2 => "smallint",
            4 => "int",
            _ => "bigint",
        },
        TdsDataType::FltN if bytes == 4 => "real",
        TdsDataType::FltN => "float",
        TdsDataType::MoneyN if bytes == 4 => "smallmoney",
        TdsDataType::MoneyN => "money",
        TdsDataType::DateTimeN if bytes == 4 => "smalldatetime",
        TdsDataType::DateTimeN => "datetime",
        TdsDataType::BitN => "bit",
        TdsDataType::DecimalN => "decimal",
        TdsDataType::NumericN => "numeric",
        TdsDataType::DateN => "date",
        TdsDataType::TimeN => "time",
        TdsDataType::DateTime2N => "datetime2",
        TdsDataType::DateTimeOffsetN => "datetimeoffset",
        TdsDataType::Guid => "uniqueidentifier",
        TdsDataType::SsVariant => "sql_variant",
        TdsDataType::Udt => {
            let udt = metadata.type_info.udt_info();
            return udt.map_or_else(|| "udt".to_owned(), |udt| udt.type_name().to_owned());
        }
        _ => metadata.data_type.get_meta_type_name().unwrap_or("unknown"),
    };
    name.to_owned()
}

/// Anything that has no exact `Value` keeps its text.
pub(crate) fn decode(value: ColumnValues) -> Value {
    match value {
        ColumnValues::Null => Value::Null,
        ColumnValues::Bit(truth) => Value::Bool(truth),
        ColumnValues::TinyInt(number) => Value::Int32(number.into()),
        ColumnValues::SmallInt(number) => Value::Int32(number.into()),
        ColumnValues::Int(number) => Value::Int32(number),
        ColumnValues::BigInt(number) => Value::Int64(number),
        // Widened, 0.1 becomes 0.10000000149011612. The server reads the short text back as the
        // same `real`.
        ColumnValues::Real(number) => {
            let text = number.to_string();
            Value::Double(text.parse().unwrap_or_else(|_| number.into()))
        }
        ColumnValues::Float(number) => Value::Double(number),
        ColumnValues::Decimal(number) | ColumnValues::Numeric(number) => {
            Value::Decimal(number.to_decimal_string())
        }
        ColumnValues::Money(money) => Value::Decimal(money_text(whole(&money))),
        ColumnValues::SmallMoney(money) => Value::Decimal(money_text(money.int_val.into())),
        ColumnValues::String(text) => match text.encoding_type() {
            EncodingType::DelayedSet => Value::Bytes(text.into_parts().0),
            EncodingType::Utf8 | EncodingType::Utf16 | EncodingType::LcidBased(_) => {
                Value::Text(text.to_utf8_string())
            }
        },
        ColumnValues::Bytes(bytes) => Value::Bytes(bytes),
        ColumnValues::Uuid(id) => Value::Uuid(id),
        ColumnValues::Xml(xml) => tagged(("xml", xml.as_string().trim_start_matches('\u{feff}'))),
        ColumnValues::Json(json) => Value::Json(json.as_string()),
        ColumnValues::Vector(vector) => tagged(("vector", &vector_text(&vector))),
        ColumnValues::Date(day) => {
            or_unknown(on_day((FIRST_DAY, day.get_days().into())).map(Value::Date))
        }
        ColumnValues::Time(at) => or_unknown(time_of_day(&at).map(Value::Time)),
        ColumnValues::DateTime(at) => or_unknown(date_time(&at).map(Value::Timestamp)),
        ColumnValues::SmallDateTime(at) => {
            let minutes = Duration::minutes(at.time.into());
            let day = on_day((EPOCH, at.days.into()));
            or_unknown(
                day.and_then(|day| day.midnight().checked_add(minutes))
                    .map(Value::Timestamp),
            )
        }
        ColumnValues::DateTime2(at) => or_unknown(date_time2(&at).map(Value::Timestamp)),
        ColumnValues::DateTimeOffset(at) => {
            or_unknown(date_time_offset(&at).map(Value::TimestampTz))
        }
    }
}

fn tagged((type_name, text): (&str, &str)) -> Value {
    Value::Tagged {
        type_name: type_name.to_owned(),
        text: text.to_owned(),
    }
}

/// The server has no such value.
fn or_unknown(value: Option<Value>) -> Value {
    value.unwrap_or_else(|| tagged(("unknown", "a date out of range")))
}

fn whole(money: &SqlMoney) -> i64 {
    let low = u32::from_ne_bytes(money.lsb_part.to_ne_bytes());
    (i64::from(money.msb_part) << 32) | i64::from(low)
}

/// In ten thousandths.
fn money_text(money: i64) -> String {
    let sign = if money < 0 { "-" } else { "" };
    let size = money.unsigned_abs();
    format!("{sign}{}.{:04}", size / 10_000, size % 10_000)
}

fn vector_text(vector: &SqlVector) -> String {
    let numbers = vector.as_f32().unwrap_or_default().iter();
    let numbers: Vec<_> = numbers.map(ToString::to_string).collect();
    format!("[{}]", numbers.join(","))
}

fn on_day((first, days): (Date, i64)) -> Option<Date> {
    first.checked_add(Duration::days(days))
}

/// The driver's field says nanoseconds, but holds hundreds of them.
fn time_of_day(at: &SqlTime) -> Option<Time> {
    let nanoseconds = at.time_nanoseconds.checked_mul(100)?;
    time_after_midnight(nanoseconds)
}

fn time_after_midnight(nanoseconds: u64) -> Option<Time> {
    let seconds = u32::try_from(nanoseconds / 1_000_000_000).ok()?;
    let rest = u32::try_from(nanoseconds % 1_000_000_000).ok()?;
    let part = |unit: u32, size: u32| u8::try_from(seconds / unit % size).ok();
    Time::from_hms_nano(part(3_600, 60)?, part(60, 60)?, part(1, 60)?, rest).ok()
}

/// Rounded to milliseconds, as the server shows it and reads it back.
fn date_time(at: &SqlDateTime) -> Option<PrimitiveDateTime> {
    let milliseconds = (u64::from(at.time) * 10_000 / TICKS_PER_SECOND + 5) / 10;
    let time = time_after_midnight(milliseconds * 1_000_000)?;
    Some(on_day((EPOCH, at.days.into()))?.with_time(time))
}

fn date_time2(at: &SqlDateTime2) -> Option<PrimitiveDateTime> {
    Some(on_day((FIRST_DAY, at.days.into()))?.with_time(time_of_day(&at.time)?))
}

/// The server sends the time in UTC.
fn date_time_offset(at: &SqlDateTimeOffset) -> Option<OffsetDateTime> {
    let offset = UtcOffset::from_whole_seconds(i32::from(at.offset) * 60).ok()?;
    date_time2(&at.datetime2)?
        .assume_utc()
        .checked_to_offset(offset)
}

#[cfg(test)]
mod tests {
    use time::macros::{datetime, time};

    use super::*;

    #[test]
    fn money_keeps_every_digit() {
        for (low, high, text) in [
            (15_000, 0, "1.5000"),
            (-1, -1, "-0.0001"),
            (-1, i32::MAX, "922337203685477.5807"),
            (0, i32::MIN, "-922337203685477.5808"),
        ] {
            assert_eq!(money_text(whole(&SqlMoney::from((low, high)))), text);
        }
    }

    #[test]
    fn a_datetime_is_rounded_as_the_server_does() {
        for (ticks, expected) in [
            (0, time!(00:00)),
            (1, time!(00:00:00.003)),
            (2, time!(00:00:00.007)),
            (299, time!(00:00:00.997)),
            (300, time!(00:00:01)),
            (25_919_999, time!(23:59:59.997)),
        ] {
            let at = SqlDateTime {
                days: 1,
                time: ticks,
            };
            assert_eq!(
                date_time(&at),
                Some(date!(1900 - 01 - 02).with_time(expected))
            );
        }
    }

    #[test]
    fn the_time_of_an_offset_is_local() {
        let time = SqlTime {
            time_nanoseconds: 0,
            scale: 7,
        };
        let at = SqlDateTimeOffset {
            datetime2: SqlDateTime2 { days: 0, time },
            offset: 600,
        };
        assert_eq!(date_time_offset(&at), Some(datetime!(0001-01-01 10:00 +10)));
    }
}
