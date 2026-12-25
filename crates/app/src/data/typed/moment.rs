//! Dates and times as the grid writes them.

use time::{Date, Month, OffsetDateTime, PrimitiveDateTime, Time, UtcOffset};

pub fn date(text: &str) -> Option<Date> {
    let mut parts = text.splitn(3, '-');
    let year = number(parts.next()?, 4..=4)?;
    let month = number(parts.next()?, 2..=2)?;
    let day = number(parts.next()?, 2..=2)?;
    let month = Month::try_from(u8::try_from(month).ok()?).ok()?;
    let year = i32::try_from(year).ok()?;
    Date::from_calendar_date(year, month, u8::try_from(day).ok()?).ok()
}

/// Seconds may be left out.
pub fn time(text: &str) -> Option<Time> {
    let (clock, fraction) = match text.split_once('.') {
        Some((clock, fraction)) => (clock, nanoseconds(fraction)?),
        None => (text, 0),
    };
    let [hour, minute, second] = clock_parts(clock)?;
    Time::from_hms_nano(hour, minute, second, fraction).ok()
}

pub fn date_time(text: &str) -> Option<PrimitiveDateTime> {
    let (day, clock) = text.split_once([' ', 'T'])?;
    Some(PrimitiveDateTime::new(date(day)?, time(clock)?))
}

pub fn date_time_with_offset(text: &str) -> Option<OffsetDateTime> {
    if let Some(utc) = text.strip_suffix('Z') {
        return Some(date_time(utc)?.assume_utc());
    }
    // The first two dashes are in the date.
    let sign = text
        .rfind(['+', '-'])
        .filter(|at| *at > "2026-12-23".len())?;
    let [hours, minutes, seconds] = clock_parts(&text[sign + 1..])?.map(u8::cast_signed);
    let offset = match text[sign..].starts_with('-') {
        true => UtcOffset::from_hms(-hours, -minutes, -seconds),
        false => UtcOffset::from_hms(hours, minutes, seconds),
    };
    Some(date_time(&text[..sign])?.assume_offset(offset.ok()?))
}

/// Up to three numbers of two digits. Those left out are zero.
fn clock_parts(text: &str) -> Option<[u8; 3]> {
    let parts: Vec<_> = text
        .split(':')
        .map(|part| u8::try_from(number(part, 2..=2)?).ok())
        .collect::<Option<_>>()?;
    match parts[..] {
        [hours] => Some([hours, 0, 0]),
        [hours, minutes] => Some([hours, minutes, 0]),
        [hours, minutes, seconds] => Some([hours, minutes, seconds]),
        _ => None,
    }
}

fn nanoseconds(fraction: &str) -> Option<u32> {
    number(fraction, 1..=9)?;
    format!("{fraction:0<9}").parse().ok()
}

fn number(digits: &str, length: std::ops::RangeInclusive<usize>) -> Option<u32> {
    let is_number = digits.bytes().all(|digit| digit.is_ascii_digit());
    (is_number && length.contains(&digits.len())).then(|| digits.parse().ok())?
}
