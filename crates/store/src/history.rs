use std::time::Duration;

use datawicket_core::{
    connection::{AgentId, ConnectionId, RequestId},
    operation::Risk,
};
use rusqlite::{OptionalExtension, Row, params};
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;

use crate::{
    Area, Store, StoreError,
    column::{Json, Millis, Text, Timestamp},
    store::Scope,
};

/// For each owner, so that a busy agent pushes out only its own. Also apart for what only read or
/// was never answered, because an agent can send as much of that as it likes.
const ENTRIES_KEPT: u32 = 10_000;
/// Of their sources and reasons. The newest entry stays even when it alone is larger.
const BYTES_KEPT: u32 = 32 * 1024 * 1024;

/// How much of the text of a run is in a list of runs.
const EXCERPT_CHARACTERS: u32 = 200;
/// Enough to see what somebody uses, and quick to read after every run.
const RECENT_ENTRIES: u32 = 500;
const RECENT_CHARACTERS: u32 = 10_000;

/// What was run, and what was decided about it. Entries stay when their connection or agent is
/// deleted, and until their owner has too many newer ones.
#[derive(Clone)]
pub struct History {
    store: Store,
}

#[derive(Clone, PartialEq, Eq)]
pub struct HistoryEntry {
    pub connection: ConnectionId,
    /// `None` when the user ran it.
    pub agent: Option<AgentId>,
    /// Where the source started out. `None` on engines without a choice, and in entries from
    /// before it was kept.
    pub database: Option<String>,
    pub source: String,
    pub started_at: OffsetDateTime,
    /// Kept to the millisecond.
    pub took: Duration,
    pub rows: u64,
    pub outcome: RunOutcome,
    /// Whether it got as far as an operation that may change data. Reads never push these out.
    pub may_have_changed: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunOutcome {
    Succeeded,
    Failed,
    Cancelled,
    Refused,
    /// The connection or the app went away, so the server may or may not have run it.
    Lost,
}

/// Newer runs have higher ones.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct HistoryId(i64);

/// Which runs to list.
#[derive(Clone, PartialEq, Eq)]
pub struct HistoryFilter {
    /// All of them are in the text, in any order. Case only matters outside ASCII.
    pub words: Vec<String>,
    pub connection: Option<ConnectionId>,
    pub ran_by: RanByFilter,
    pub outcome: Option<RunOutcome>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RanByFilter {
    Anyone,
    You,
    Agents,
}

/// A run in a list.
#[derive(Clone, PartialEq, Eq)]
pub struct ListedRun {
    pub id: HistoryId,
    pub connection: ConnectionId,
    pub ran_by: RanBy,
    /// The start of the text.
    pub excerpt: String,
    pub started_at: OffsetDateTime,
    pub took: Duration,
    pub rows: u64,
    pub outcome: RunOutcome,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RanBy {
    You,
    Agent(String),
    DeletedAgent,
}

/// A finished decision. Requests still waiting are never saved, so nothing on disk can approve one.
#[derive(Clone, PartialEq, Eq)]
pub struct Approval {
    pub id: RequestId,
    pub agent: AgentId,
    pub connection: ConnectionId,
    /// Only the start of it for [`ApprovalDecision::Denied`].
    pub source: String,
    pub reason: String,
    pub risk: Risk,
    pub asked_at: OffsetDateTime,
    pub decided_at: OffsetDateTime,
    pub decision: ApprovalDecision,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalDecision {
    Approved,
    /// Together with changes from then on, for an hour.
    ApprovedForAnHour,
    Rejected,
    Expired,
    /// By the rules, so nobody was asked, or by a rule that changed after someone was.
    Denied,
}

impl History {
    pub fn new(store: Store) -> Self {
        Self { store }
    }

    /// Newest first.
    pub async fn load(&self) -> Result<Vec<HistoryEntry>, StoreError> {
        self.store
            .read(|scope| {
                let mut statement = scope
                    .sql
                    .prepare("select * from history order by id desc")?;
                let entries = statement
                    .query_map([], read_entry)?
                    .collect::<Result<_, _>>()?;
                Ok(entries)
            })
            .await
    }

    /// Newest first.
    pub async fn list(&self, filter: HistoryFilter) -> Result<Vec<ListedRun>, StoreError> {
        self.store
            .read(move |scope| {
                let mut statement = scope.sql.prepare(
                    "select history.id, connection_id, agent_id, agents.name as agent_name,
                         substr(source, 1, ?1) as excerpt, started_at, took_ms, rows, outcome
                     from history left join agents on agents.id = agent_id
                     where not exists (select 1 from json_each(?2)
                             where instr(lower(source), lower(value)) = 0)
                         and (?3 is null or connection_id = ?3)
                         and (?4 = 'anyone' or (agent_id is null) = (?4 = 'you'))
                         and (?5 is null or outcome = ?5)
                     order by history.id desc",
                )?;
                let filter = params![
                    EXCERPT_CHARACTERS,
                    Json(filter.words),
                    filter.connection.map(Text),
                    Text(filter.ran_by),
                    filter.outcome.map(Text),
                ];
                let runs = statement
                    .query_map(filter, read_listed_run)?
                    .collect::<Result<_, _>>()?;
                Ok(runs)
            })
            .await
    }

    /// What you ran, newest first. A text that ran more than once on a connection is there once.
    pub async fn list_yours(&self) -> Result<Vec<ListedRun>, StoreError> {
        self.store
            .read(|scope| {
                let mut statement = scope.sql.prepare(
                    "select id, connection_id, agent_id, null as agent_name,
                         substr(source, 1, ?1) as excerpt, started_at, took_ms, rows, outcome
                     from history
                     where id in (select max(id) from history where agent_id is null
                             group by connection_id, source)
                     order by id desc",
                )?;
                let runs = statement
                    .query_map([EXCERPT_CHARACTERS], read_listed_run)?
                    .collect::<Result<_, _>>()?;
                Ok(runs)
            })
            .await
    }

    /// The run with its whole text.
    pub async fn find(&self, id: HistoryId) -> Result<HistoryEntry, StoreError> {
        self.store
            .read(move |scope| {
                let mut statement = scope.sql.prepare("select * from history where id = ?1")?;
                let entry = statement.query_row([id.0], read_entry).optional()?;
                entry.ok_or(StoreError::NotFound)
            })
            .await
    }

    /// What the user ran last on one connection, each cut off after 10,000 characters.
    pub async fn load_recent_sources(
        &self,
        connection: ConnectionId,
    ) -> Result<Vec<String>, StoreError> {
        self.store
            .read(move |scope| {
                let mut statement = scope.sql.prepare(
                    "select substr(source, 1, ?1) from history
                     where connection_id = ?2 and agent_id is null
                     order by id desc limit ?3",
                )?;
                let limits = params![RECENT_CHARACTERS, Text(connection), RECENT_ENTRIES];
                let sources = statement
                    .query_map(limits, |row| row.get(0))?
                    .collect::<Result<_, _>>()?;
                Ok(sources)
            })
            .await
    }

    pub async fn record(&self, entry: HistoryEntry) -> Result<(), StoreError> {
        self.store
            .write(&[Area::History], move |scope| {
                insert_entry(scope, &entry)?;
                scope.sql.execute(
                    "delete from history where id in (
                         select id from (
                             select id, row_number() over newest as place,
                                 sum(octet_length(source)) over newest as bytes
                             from history where agent_id is ?1 and may_have_changed = ?4
                             window newest as (order by id desc rows unbounded preceding))
                         where place > ?2 or (place > 1 and bytes > ?3))",
                    params![
                        entry.agent.map(Text),
                        ENTRIES_KEPT,
                        BYTES_KEPT,
                        entry.may_have_changed,
                    ],
                )?;
                Ok(())
            })
            .await
    }

    /// Decisions made at or after `since`, newest first.
    pub async fn load_approvals(&self, since: OffsetDateTime) -> Result<Vec<Approval>, StoreError> {
        self.store
            .read(move |scope| {
                let mut statement = scope.sql.prepare(
                    "select * from approvals where decided_at >= ?1
                     order by decided_at desc, id desc",
                )?;
                let approvals = statement
                    .query_map([Timestamp(since)], read_approval)?
                    .collect::<Result<_, _>>()?;
                Ok(approvals)
            })
            .await
    }

    pub async fn record_approval(&self, approval: Approval) -> Result<(), StoreError> {
        self.store
            .write(&[Area::History], move |scope| {
                insert_approval(scope, &approval)?;
                scope.sql.execute(
                    "delete from approvals where id in (
                         select id from (
                             select id, row_number() over newest as place,
                                 sum(octet_length(source) + octet_length(reason)) over newest
                                     as bytes
                             from approvals where agent_id = ?1
                                 and (decision in ('denied', 'expired'))
                                     = (?4 in ('denied', 'expired'))
                             window newest as
                                 (order by decided_at desc, id desc rows unbounded preceding))
                         where place > ?2 or (place > 1 and bytes > ?3))",
                    params![
                        Text(approval.agent),
                        ENTRIES_KEPT,
                        BYTES_KEPT,
                        Text(approval.decision),
                    ],
                )?;
                Ok(())
            })
            .await
    }
}

fn read_entry(row: &Row<'_>) -> rusqlite::Result<HistoryEntry> {
    Ok(HistoryEntry {
        connection: row.get::<_, Text<_>>("connection_id")?.0,
        agent: row
            .get::<_, Option<Text<_>>>("agent_id")?
            .map(|Text(id)| id),
        database: row.get("database")?,
        source: row.get("source")?,
        started_at: row.get::<_, Timestamp>("started_at")?.0,
        took: row.get::<_, Millis>("took_ms")?.0,
        rows: row.get("rows")?,
        outcome: row.get::<_, Text<_>>("outcome")?.0,
        may_have_changed: row.get("may_have_changed")?,
    })
}

fn read_listed_run(row: &Row<'_>) -> rusqlite::Result<ListedRun> {
    let agent = row.get::<_, Option<Text<AgentId>>>("agent_id")?;
    Ok(ListedRun {
        id: HistoryId(row.get("id")?),
        connection: row.get::<_, Text<_>>("connection_id")?.0,
        ran_by: match (agent, row.get("agent_name")?) {
            (None, _) => RanBy::You,
            (Some(_), Some(name)) => RanBy::Agent(name),
            (Some(_), None) => RanBy::DeletedAgent,
        },
        excerpt: row.get("excerpt")?,
        started_at: row.get::<_, Timestamp>("started_at")?.0,
        took: row.get::<_, Millis>("took_ms")?.0,
        rows: row.get("rows")?,
        outcome: row.get::<_, Text<_>>("outcome")?.0,
    })
}

fn insert_entry(scope: &Scope<'_>, entry: &HistoryEntry) -> Result<(), StoreError> {
    scope.sql.execute(
        "insert into history
             (connection_id, agent_id, source, started_at, took_ms, rows, outcome,
              may_have_changed, database)
         values (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        params![
            Text(entry.connection),
            entry.agent.map(Text),
            entry.source,
            Timestamp(entry.started_at),
            Millis(entry.took),
            entry.rows,
            Text(entry.outcome),
            entry.may_have_changed,
            entry.database,
        ],
    )?;
    Ok(())
}

fn read_approval(row: &Row<'_>) -> rusqlite::Result<Approval> {
    Ok(Approval {
        id: row.get::<_, Text<_>>("id")?.0,
        agent: row.get::<_, Text<_>>("agent_id")?.0,
        connection: row.get::<_, Text<_>>("connection_id")?.0,
        source: row.get("source")?,
        reason: row.get("reason")?,
        risk: row.get::<_, Text<_>>("risk")?.0,
        asked_at: row.get::<_, Timestamp>("asked_at")?.0,
        decided_at: row.get::<_, Timestamp>("decided_at")?.0,
        decision: row.get::<_, Text<_>>("decision")?.0,
    })
}

fn insert_approval(scope: &Scope<'_>, approval: &Approval) -> Result<(), StoreError> {
    scope.sql.execute(
        "insert into approvals (id, agent_id, connection_id, source, reason, risk, asked_at,
             decided_at, decision)
         values (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        params![
            Text(approval.id),
            Text(approval.agent),
            Text(approval.connection),
            approval.source,
            approval.reason,
            Text(approval.risk),
            Timestamp(approval.asked_at),
            Timestamp(approval.decided_at),
            Text(approval.decision),
        ],
    )?;
    Ok(())
}
