use objc2_foundation::{NSDate, NSTimeZone};
use time::{OffsetDateTime, UtcOffset};

/// The same moment on the person's clock. In UTC if macOS names an offset that cannot be.
pub fn local(moment: OffsetDateTime) -> OffsetDateTime {
    let since = (moment - OffsetDateTime::UNIX_EPOCH).as_seconds_f64();
    let date = NSDate::dateWithTimeIntervalSince1970(since);
    let seconds = NSTimeZone::localTimeZone().secondsFromGMTForDate(&date);
    let offset = i32::try_from(seconds)
        .ok()
        .and_then(|seconds| UtcOffset::from_whole_seconds(seconds).ok());
    moment.to_offset(offset.unwrap_or(UtcOffset::UTC))
}

/// Such as "14:30".
pub fn clock(moment: OffsetDateTime) -> String {
    format!("{:02}:{:02}", moment.hour(), moment.minute())
}

/// Such as "4 Dec 2026".
pub fn date(moment: OffsetDateTime) -> String {
    let month: String = moment.month().to_string().chars().take(3).collect();
    format!("{} {month} {}", moment.day(), moment.year())
}

#[cfg(test)]
mod tests {
    use time::macros::datetime;

    use super::*;

    #[test]
    fn times_and_dates_are_short() {
        let moment = datetime!(2026-12-04 09:05:59 +10);
        assert_eq!(clock(moment), "09:05");
        assert_eq!(date(moment), "4 Dec 2026");
    }

    #[test]
    fn the_local_time_is_the_same_moment() {
        let moment = datetime!(2026-06-04 09:05:59 UTC);
        assert_eq!(local(moment), moment);
    }
}
