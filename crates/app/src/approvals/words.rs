//! What the person reads about a request beside its title.

use datawicket_access::{Effect, Levels, Reason};
use datawicket_core::{
    connection::{Connection, ConnectionId},
    engine::{DatabaseChoice, Matched, Returns},
    operation::Risk,
};
use datawicket_runtime::{Counted, Moment, OperationPreview, WhyAsked};
use datawicket_store::ApprovalDecision;
use time::{Duration, OffsetDateTime};

use super::titles::unit;
use crate::{
    agents::{quoted, shortened, visible},
    console::{count, time_since},
};

const LONGEST: usize = 400;

/// Names and the like, which the agent can have chosen.
pub fn plain(text: &str) -> String {
    shortened(&visible(text), LONGEST)
}

/// How many rows an operation reaches, as far as is known.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reach {
    Known(String),
    /// Nothing is wrong, but there is no number.
    NotKnown(&'static str),
    /// It was right once.
    Old(String),
    Failed(String),
}

impl Reach {
    /// All of what is shown for it.
    pub fn in_words(&self) -> String {
        match self {
            Self::Known(words) | Self::Failed(words) => words.clone(),
            Self::NotKnown(words) => (*words).to_owned(),
            Self::Old(words) => format!("{OUT_OF_DATE}: {words}"),
        }
    }
}

pub const OUT_OF_DATE: &str = "Out of date. Data on this connection may have changed since";

pub fn reach_of(preview: &OperationPreview, returns: Returns) -> Reach {
    match preview {
        OperationPreview::Awaited => Reach::NotKnown("Still counting"),
        OperationPreview::Ready(counted) => match number(counted, returns) {
            Ok(words) => Reach::Known(words),
            Err(why) => Reach::NotKnown(why),
        },
        OperationPreview::OutOfDate(counted) => match number(counted, returns) {
            Ok(words) => Reach::Old(words),
            Err(why) => Reach::Old(why.to_owned()),
        },
        OperationPreview::Failed(error) => {
            // A server can repeat what the agent wrote.
            let message = quoted((&error.to_string(), LONGEST));
            Reach::Failed(format!("Could not be counted: {message}"))
        }
        OperationPreview::NotCounted => Reach::NotKnown("Not counted"),
    }
}

fn number(counted: &Counted, returns: Returns) -> Result<String, &'static str> {
    let when = time_since(counted.at);
    match counted.preview.matched {
        Matched::Exact(number) => Ok(format!("{}, counted {when}", count(number, unit(returns)))),
        Matched::WhenCounted(number) => Ok(format!(
            "{}, counted {when}. The filter can match other {}s when it runs.",
            count(number, unit(returns)),
            unit(returns)
        )),
        Matched::Estimate(number) => Ok(format!(
            "About {}, estimated {when}",
            count(number, unit(returns))
        )),
        Matched::Unknown => Err("Not known"),
        Matched::DependsOnEarlier => Err("Depends on what runs before it"),
    }
}

pub fn risk_word(risk: Risk) -> &'static str {
    match risk {
        Risk::Read => "Read data",
        Risk::Change => "Change data",
        Risk::High => "High risk change",
    }
}

/// The word after "are set to".
pub const ASK: &str = "Ask";

/// What a level is about, and whether the person set it to ask.
pub enum Why {
    /// Goes before "Ask".
    SetTo(String),
    Other(&'static str),
}

impl Why {
    pub fn in_words(&self) -> String {
        match self {
            Self::SetTo(words) => format!("{words} {ASK}"),
            Self::Other(words) => (*words).to_owned(),
        }
    }
}

/// `levels` are those of now, which can be others than when it asked.
pub fn why((why, connection, levels): (WhyAsked, &str, Option<Levels>)) -> Why {
    match why {
        WhyAsked::Rule(Reason::ConnectionLevel(risk)) => {
            let what = match risk {
                Risk::Read => "Reads",
                Risk::Change => "Changes",
                Risk::High => "High risk changes",
            };
            let are = match levels.map(|levels| levels.effect(risk)) {
                Some(Effect::Ask) => "are",
                Some(Effect::Allow | Effect::Deny) | None => "were",
            };
            Why::SetTo(format!("{what} on {connection} {are} set to"))
        }
        WhyAsked::Rule(
            Reason::ConnectionHidden | Reason::DropsDatabase | Reason::TemporaryGrant,
        ) => Why::Other("A rule for agents asks for it"),
        WhyAsked::MoreThanItSeemed => {
            Why::Other("While it ran, it turned out to do more than was allowed")
        }
    }
}

/// Where the source starts out. A script can still go to another one.
pub fn database((connection, databases): (&Connection, DatabaseChoice)) -> Option<String> {
    let own = connection.target.database.clone();
    let default = match databases {
        DatabaseChoice::OnePerConnection => None,
        DatabaseChoice::OnePerRun { default } => Some(default.to_owned()),
    };
    own.or(default).map(|name| visible(&name))
}

/// Said beside the buttons, because the list of operations is not what is approved.
pub fn covers((risk, asked): (Risk, Moment)) -> String {
    let most = match risk {
        Risk::Read => "reading data",
        Risk::Change => "changing data",
        Risk::High => "high risk changes",
    };
    let covers = format!(
        "This runs the whole source once and covers everything it does up to {most}, not only \
         what is listed."
    );
    match asked {
        Moment::BeforeItRan => covers,
        Moment::WhileItRan { .. } => format!("{covers} It starts again from the beginning."),
    }
}

/// The button for more than this request. Only changes can be allowed ahead.
pub fn for_an_hour(
    (risk, levels, reader): (Risk, Option<Levels>, Option<ConnectionId>),
) -> Option<&'static str> {
    match (risk, levels?.read) {
        (Risk::Read | Risk::High, _) => None,
        (Risk::Change, Effect::Ask) if reader.is_some() => {
            Some("Allow reads and changes on writer for 1 hour")
        }
        (Risk::Change, Effect::Ask) => Some("Allow reads and changes for 1 hour"),
        (Risk::Change, Effect::Allow | Effect::Deny) => Some("Allow changes for 1 hour"),
    }
}

/// Such as "9:12".
pub fn time_left((until, now): (OffsetDateTime, OffsetDateTime)) -> String {
    let left = (until - now).max(Duration::ZERO).whole_seconds();
    format!("{}:{:02}", left / 60, left % 60)
}

/// For a screen reader, which would say each second if it got them.
pub fn minutes_left((until, now): (OffsetDateTime, OffsetDateTime)) -> String {
    match u64::try_from((until - now).whole_minutes()) {
        Ok(0) | Err(_) => "less than a minute".to_owned(),
        Ok(minutes) => count(minutes, "minute"),
    }
}

pub fn decision_word(decision: ApprovalDecision) -> &'static str {
    match decision {
        ApprovalDecision::Approved => "Approved once",
        ApprovalDecision::ApprovedForAnHour => "Approved, with changes for an hour",
        ApprovalDecision::Rejected => "Rejected",
        ApprovalDecision::Expired => "Not answered in time",
        ApprovalDecision::Denied => "Denied by your rules",
    }
}

#[cfg(test)]
mod tests {
    use datawicket_core::engine::EngineError;

    use super::{super::titles::tests::counted, *};

    #[test]
    fn no_missing_count_reads_like_a_number() {
        let of = |matched| OperationPreview::Ready(counted(matched));
        let known = |words: &str| Reach::Known(words.to_owned());
        for (preview, expected) in [
            (of(Matched::Exact(0)), known("0 rows, counted just now")),
            (
                of(Matched::WhenCounted(1)),
                known("1 row, counted just now. The filter can match other rows when it runs."),
            ),
            (
                of(Matched::Estimate(1_284)),
                known("About 1,284 rows, estimated just now"),
            ),
            (of(Matched::Unknown), Reach::NotKnown("Not known")),
            (
                of(Matched::DependsOnEarlier),
                Reach::NotKnown("Depends on what runs before it"),
            ),
            (OperationPreview::Awaited, Reach::NotKnown("Still counting")),
            (OperationPreview::NotCounted, Reach::NotKnown("Not counted")),
            (
                OperationPreview::OutOfDate(counted(Matched::Exact(7))),
                Reach::Old("7 rows, counted just now".to_owned()),
            ),
            (
                OperationPreview::OutOfDate(counted(Matched::Unknown)),
                Reach::Old("Not known".to_owned()),
            ),
        ] {
            assert_eq!(reach_of(&preview, Returns::Rows), expected);
        }
        let failed = reach_of(&OperationPreview::Failed(EngineError::Lost), Returns::Rows);
        assert!(matches!(failed, Reach::Failed(_)));
    }

    #[test]
    fn time_left_counts_down_to_zero() {
        let now = OffsetDateTime::UNIX_EPOCH;
        for (seconds, expected) in [(552, "9:12"), (600, "10:00"), (5, "0:05"), (-3, "0:00")] {
            assert_eq!(time_left((now + Duration::seconds(seconds), now)), expected);
        }
    }

    #[test]
    fn a_screen_reader_does_not_get_the_seconds() {
        let now = OffsetDateTime::UNIX_EPOCH;
        for (seconds, expected) in [
            (600, "10 minutes"),
            (599, "9 minutes"),
            (540, "9 minutes"),
            (60, "1 minute"),
            (59, "less than a minute"),
            (-90, "less than a minute"),
        ] {
            let until = now + Duration::seconds(seconds);
            assert_eq!(minutes_left((until, now)), expected);
        }
    }

    #[test]
    fn an_hour_is_only_offered_for_changes() {
        let levels = |read| Levels {
            read,
            change: Effect::Ask,
            high: Effect::Ask,
        };
        let changes = Some("Allow changes for 1 hour");
        for (risk, levels, expected) in [
            (Risk::Change, Some(levels(Effect::Allow)), changes),
            (Risk::Change, Some(levels(Effect::Deny)), changes),
            (
                Risk::Change,
                Some(levels(Effect::Ask)),
                Some("Allow reads and changes for 1 hour"),
            ),
            // Nobody can say yet what it would allow.
            (Risk::Change, None, None),
            (Risk::Read, Some(levels(Effect::Ask)), None),
            (Risk::High, Some(levels(Effect::Allow)), None),
        ] {
            assert_eq!(for_an_hour((risk, levels, None)), expected);
            let reader = Some(ConnectionId::generate());
            let paired = match (risk, levels.map(|it| it.read)) {
                (Risk::Change, Some(Effect::Ask)) => {
                    Some("Allow reads and changes on writer for 1 hour")
                }
                _ => expected,
            };
            assert_eq!(for_an_hour((risk, levels, reader)), paired);
        }
    }

    #[test]
    fn a_level_that_was_changed_is_not_said_to_be_set() {
        let asked = WhyAsked::Rule(Reason::ConnectionLevel(Risk::Change));
        let set_to = |change| {
            let levels = Levels {
                read: Effect::Allow,
                change,
                high: Effect::Ask,
            };
            match why((asked, "shop", Some(levels))) {
                Why::SetTo(words) => words,
                Why::Other(words) => words.to_owned(),
            }
        };
        assert_eq!(set_to(Effect::Ask), "Changes on shop are set to");
        assert_eq!(set_to(Effect::Allow), "Changes on shop were set to");
    }
}
