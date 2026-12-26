//! Turns what became of a query into an answer. Never says that nothing happened, because the
//! list of changes cannot promise that.

use std::sync::Arc;

use datawicket_access::Reason;
use datawicket_core::{
    connection::RequestId,
    engine::Stop,
    operation::{Operation, Risk},
    value::Value,
};
use serde::Serialize;
use serde_json::{
    Error,
    value::{RawValue, to_raw_value},
};

use super::{
    answer::{Answer, Kind},
    room::{LONGEST_TEXT, Room, cut, document_value, row},
    unknown::{Place, place},
};
use crate::broker::{
    AgentFailure, AgentResult, BrokerError, Change, ChangeEnding, Changes, DenyReason, Outcome,
    RowSet, StoppedRun,
};

const LONGEST_STATEMENT: usize = 300;

/// Hidden, deleted and changed are the same to an agent.
const CONNECTION_IS_GONE: &str = "The connection was changed, or is not there any more. Call list_connections to see what you can use now.";

const WHAT_IS_LISTED: &str = "A change that was rolled back is listed too. One that is made by something the query uses, such as a function, a trigger, an operator or a cast, is not.";

const MAY_GO_ON: &str = "The database did not confirm that the query ended, so it may still be running, and its changes may still happen. Make sure that it has ended, or ask the user to, before you check what was changed, send any of it again or give it to the user.";

/// The rest of what is known about a query that failed.
#[derive(Debug, Default)]
pub(super) struct Hints {
    pub source: Option<Arc<str>>,
    pub closest: Option<String>,
}

#[derive(Serialize, Default)]
struct Report<'a> {
    /// Comes before everything else that needs much room.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    changes: Vec<Box<RawValue>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    more_changes: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    needs_approval: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<Refusal>,
    #[serde(skip_serializing_if = "Option::is_none")]
    did_you_mean: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    results: Vec<Rows<'a>>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    values: Vec<Named>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    printed: Vec<Box<RawValue>>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    notices: Vec<Box<RawValue>>,
}

#[derive(Serialize)]
struct ChangeMade {
    statement: String,
    status: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    affected: Option<u64>,
}

#[derive(Serialize)]
struct Refusal {
    message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    code: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    line: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    column: Option<usize>,
}

#[derive(Serialize)]
struct Rejection {
    note: String,
}

#[derive(Serialize)]
struct Rows<'a> {
    columns: Vec<&'a str>,
    types: Vec<&'a str>,
    rows: Vec<Box<RawValue>>,
}

#[derive(Serialize)]
struct Named {
    name: String,
    value: Box<RawValue>,
}

pub(super) fn outcome((outcome, hints): (Outcome<AgentFailure>, Hints)) -> Result<Answer, Error> {
    match outcome {
        Outcome::Done(result) => done(&result),
        Outcome::Pending { request, .. } => Ok(unfinished((
            "The user was asked to approve this query and has not answered yet. They have ten minutes from when they were asked.",
            request,
        ))),
        Outcome::Running { request } => Ok(unfinished((
            "The query is still running. Nobody has to answer anything at the moment.",
            request,
        ))),
        Outcome::Denied { reason, changes } => {
            problem((denied(reason), Report::default(), &changes))
        }
        Outcome::Rejected { note, .. } => rejected(note),
        Outcome::Expired { .. } => Ok(Answer::plain((
            Kind::Problem,
            "The user did not answer in time. Ask them before you send this query again.",
        ))),
        Outcome::StoppedPartWay { changes, needs } => {
            let report = Report {
                needs_approval: Some(statement(&needs)),
                ..Report::default()
            };
            let words = match changes.run {
                StoppedRun::Over => {
                    "The query has a statement that needs the user's approval, so DataWicket stopped it, and it is over now. It may have changed data already, also with that statement, so do not send all of it again, or a change can be made twice. Check first what was changed. Then send only what is left, and the user is asked about it."
                }
                StoppedRun::MayGoOn => {
                    "The query has a statement that needs the user's approval, so DataWicket tried to stop it. That statement may be running already, so do not send it or anything else of the query again until you know what was changed, or a change can be made twice. After that, send only what is left, and the user is asked about it."
                }
            };
            problem((words, report, &changes))
        }
        Outcome::Failed { error, changes } => failed((error, &changes, hints)),
    }
}

/// For a call that did not become a query, or has no answer.
pub(super) fn refused(error: BrokerError) -> Result<Answer, Error> {
    let words = match error {
        BrokerError::AwaitingConsent => {
            return Ok(Answer::plain((
                Kind::Fine,
                "The user was asked whether you may use DataWicket and has not answered yet. They have ten minutes from when they were asked. Call this tool again now, and keep calling it until they have answered. Each call waits, so do not end your turn before that.",
            )));
        }
        BrokerError::Failed(error) => {
            return failed((error, &Changes::default(), Hints::default()));
        }
        BrokerError::Ending => {
            "DataWicket is closing, so it takes no more calls. Ask the user to open it again before you go on."
        }
        BrokerError::Denied(reason) => denied(reason),
        BrokerError::Paused => denied(DenyReason::Paused),
        BrokerError::Blocked => denied(DenyReason::AgentBlocked),
        BrokerError::AnotherAgentIsAsking => {
            "The user is being asked about another program first. Try again in a moment."
        }
        BrokerError::ConsentExpired => {
            "The user did not answer whether you may use DataWicket. Tell them that you need it, and try again when they are there."
        }
        BrokerError::ConsentNotSaved => {
            "The user answered whether you may use DataWicket, but the answer could not be saved. Tell them, and try again."
        }
        BrokerError::AskedRecently => {
            "The user was asked about you a short while ago and did not allow it. Do not try again for ten minutes. Tell them that you need access in DataWicket."
        }
        BrokerError::TooManyRunning => {
            "Too many of your queries are running. Wait until one of them is done, then try again."
        }
        BrokerError::TooManyWaiting => {
            "Too many of your queries are waiting. When you have calls of get_result under way, wait for those. When not, call get_result for one of the queries. Then try again."
        }
        BrokerError::SourceTooLong => "The query is too long. Send it in smaller parts.",
        BrokerError::ReasonTooLong => "The reason is too long. Give it in one sentence.",
        BrokerError::UnknownRequest => {
            "There is no result for this request_id. A result is kept for ten minutes at most. The query may have run, so check what it changed before you send it again."
        }
        BrokerError::NeedsApproval => {
            "The user has to approve everything that is read on this connection, and can only do that for a query. Use run_query, for example to read the names of the tables or collections."
        }
    };
    Ok(Answer::plain((Kind::Problem, words)))
}

fn problem((words, report, changes): (&str, Report<'_>, &Changes)) -> Result<Answer, Error> {
    let mut room = Room::new();
    room.reserve(&report)?;
    let report = report.with_changes((changes, &mut room))?;
    let words = match changes.run {
        StoppedRun::Over => words,
        StoppedRun::MayGoOn => &format!("{words} {MAY_GO_ON}"),
    };
    let words = match changes.is_empty() {
        true => words.to_owned(),
        false => format!(
            "{words} The query had already started: \"changes\" lists what it may have changed. {WHAT_IS_LISTED} Check what was changed before you send any of it again."
        ),
    };
    Answer::with_data((Kind::Problem, &words, &report))
}

fn unfinished((words, RequestId(id)): (&str, RequestId)) -> Answer {
    let next = "Call get_result now, and keep calling it until you have the result. Each call waits, so do not end your turn before that. Do not send the query again.";
    let words = format!("{words} {next}\nrequest_id: {id}");
    Answer::plain((Kind::Fine, &words))
}

fn rejected(note: Option<String>) -> Result<Answer, Error> {
    let words = "The user said no to this query. Do not send it again, and do not try to get the same result another way.";
    match note {
        Some(note) => {
            let words = format!("{words} \"note\" is what they wrote to you.");
            Answer::from_the_user((Kind::Problem, &words, &Rejection { note }))
        }
        None => {
            let words = format!("{words} Ask them how to go on.");
            Ok(Answer::plain((Kind::Problem, &words)))
        }
    }
}

fn denied(reason: DenyReason) -> &'static str {
    match reason {
        DenyReason::Rule(Reason::ConnectionHidden) => CONNECTION_IS_GONE,
        DenyReason::Rule(Reason::DropsDatabase) => {
            "Agents may never drop a database. Ask the user to do it."
        }
        DenyReason::Rule(Reason::ConnectionLevel(Risk::Read)) => {
            "The user does not let agents read on this connection. Do not try another way."
        }
        DenyReason::Rule(Reason::ConnectionLevel(Risk::Change)) => {
            "The user does not let agents change data on this connection. Do not try another way. Give the user the query to run instead."
        }
        DenyReason::Rule(Reason::ConnectionLevel(Risk::High) | Reason::TemporaryGrant) => {
            "The user does not let agents make high-risk changes on this connection. Do not try another way. Give the user the query to run instead."
        }
        DenyReason::Paused => {
            "The user has paused all agents in DataWicket. Stop, and ask them to switch agents on again if you still need it."
        }
        DenyReason::AgentBlocked => {
            "The user has blocked you in DataWicket. Do not try again. Tell them if you still need it."
        }
        DenyReason::AgentRemoved => {
            "The user has taken away your access to DataWicket. Ask them before you try again."
        }
    }
}

fn failed((error, changes, hints): (AgentFailure, &Changes, Hints)) -> Result<Answer, Error> {
    let words = match error {
        AgentFailure::Statement {
            message,
            code,
            position,
        } => {
            let source = hints.source.as_deref();
            let place = source.zip(position).and_then(place);
            let report = Report {
                error: Some(Refusal::at((message, code, place))),
                did_you_mean: hints.closest,
                ..Report::default()
            };
            let words = "The database returned an error. Correct the query and send it again. If you may not do this in the database, tell the user.";
            return problem((words, report, changes));
        }
        AgentFailure::Unsupported(what) => {
            let report = Report {
                error: Some(Refusal::at((what, None, None))),
                ..Report::default()
            };
            let words = "DataWicket does not support something in this. Write it in another way.";
            return problem((words, report, changes));
        }
        AgentFailure::CannotConnect => {
            "DataWicket cannot connect to this database. Ask the user to open the connection in DataWicket, which shows them why, and then try again."
        }
        AgentFailure::CannotSignIn => {
            "DataWicket cannot sign in to this database. Ask the user to check the connection in DataWicket, and then try again."
        }
        AgentFailure::AwsSessionExpired => {
            "The user's AWS session has expired. Ask them to sign in to AWS in DataWicket, and then try again."
        }
        AgentFailure::ConnectionChanged => CONNECTION_IS_GONE,
        AgentFailure::TooManyOperations => {
            "There are too many statements in this query. Send them in smaller parts."
        }
        AgentFailure::TimedOut(_) => {
            "This reached its time limit, and it is over now. If you still need it, ask for less: filter more, or use an index."
        }
        AgentFailure::StopUnconfirmed(stop) => &may_still_run(stop),
        AgentFailure::Cancelled => "It was stopped. Check what it did before you send it again.",
        AgentFailure::Lost => {
            "The connection to the database was lost. If the query changes data, check what it did before you send it again."
        }
        AgentFailure::Internal => {
            "Something went wrong in DataWicket. If the query changes data, check what it did first. Then try again later."
        }
    };
    problem((words, Report::default(), changes))
}

fn may_still_run(stop: Stop) -> String {
    let (what, next) = match stop {
        Stop::TimedOut(_) => (
            "This took too long.",
            " Ask for less next time: filter more, or use an index.",
        ),
        Stop::Cancelled => ("This was cancelled.", ""),
    };
    format!(
        "{what} DataWicket asked the database to stop it, but the database did not confirm that it did, so it may still be running. If the query changes data, the changes may still happen. Before you send it again, check that it is not running any more, and then what it changed.{next}"
    )
}

fn done(result: &AgentResult) -> Result<Answer, Error> {
    let mut room = Room::new();
    let report = Report::default().with_changes((&result.changes, &mut room))?;
    let report = Report {
        results: rows((&result.sets, &mut room))?,
        values: values((result, &mut room))?,
        printed: room.fill(result.output.iter().map(to_raw_value))?,
        notices: room.fill(result.notices.iter().map(to_raw_value))?,
        ..report
    };
    let mut words = vec!["The query ran."];
    if !result.changes.is_empty() {
        words.extend(["\"changes\" lists what it changed.", WHAT_IS_LISTED]);
    }
    if result.truncated || room.is_cut {
        words.push("There was more than fits in one answer, and the rest is left out. To see it, filter more, choose fewer columns, or let the database add things up.");
    }
    Answer::with_data((Kind::Fine, &words.join(" "), &report))
}

fn rows<'a>((sets, room): (&'a [RowSet], &mut Room)) -> Result<Vec<Rows<'a>>, Error> {
    let mut shown = vec![];
    for set in sets {
        let columns = set.columns.iter();
        let mut rows = Rows {
            columns: columns.clone().map(|column| &*column.name).collect(),
            types: columns.map(|column| &*column.type_name).collect(),
            rows: vec![],
        };
        if room.take(to_raw_value(&rows)?).is_none() {
            break;
        }
        rows.rows = room.fill(set.rows.iter().map(|values| row(values)))?;
        shown.push(rows);
    }
    Ok(shown)
}

fn values((result, room): (&AgentResult, &mut Room)) -> Result<Vec<Named>, Error> {
    let mut shown = vec![];
    for named in &result.values {
        let name = cut((&named.label, LONGEST_STATEMENT));
        let nothing = Named {
            name: name.clone(),
            value: to_raw_value(&())?,
        };
        if room.take(to_raw_value(&nothing)?).is_none() {
            break;
        }
        let value = if let Value::Array(items) = &named.value {
            Some(to_raw_value(&room.fill(items.iter().map(document_value))?)?)
        } else {
            room.take(document_value(&named.value)?)
        };
        let Some(value) = value else {
            break;
        };
        shown.push(Named { name, value });
    }
    Ok(shown)
}

impl Report<'_> {
    fn with_changes(self, (changes, room): (&Changes, &mut Room)) -> Result<Self, Error> {
        let made = changes.listed.iter().map(ChangeMade::from);
        let listed = room.fill(made.map(|change| to_raw_value(&change)))?;
        let more = changes.more + (changes.listed.len() - listed.len());
        Ok(Self {
            changes: listed,
            more_changes: (more > 0).then_some(more),
            ..self
        })
    }
}

impl From<&Change> for ChangeMade {
    fn from(change: &Change) -> Self {
        let (status, affected) = match change.ending {
            ChangeEnding::Done { affected } => ("done", affected),
            ChangeEnding::MayHaveRun => ("may have run", None),
        };
        Self {
            statement: statement(&change.operation),
            status,
            affected,
        }
    }
}

impl Refusal {
    fn at((message, code, place): (String, Option<String>, Option<Place>)) -> Self {
        Self {
            message: cut((&message, LONGEST_TEXT)),
            code: code.map(|code| cut((&code, LONGEST_STATEMENT))),
            line: place.map(|place| place.line),
            column: place.map(|place| place.column),
        }
    }
}

fn statement(operation: &Operation) -> String {
    cut((operation.source.trim(), LONGEST_STATEMENT))
}
