use std::time::Duration;

use datawicket_core::{
    connection::{AgentId, ConnectionId, RequestId},
    operation::Risk,
};
use rusqlite::{Row, params};
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;

use crate::{
    Area, Store, StoreError,
    column::{Millis, Text, Timestamp},
    store::Scope,
};

const ENTRIES_KEPT: u32 = 10_000;

/// What was run, and what was approved. Entries stay when their connection or agent is deleted.
#[derive(Clone)]
pub struct History {
    store: Store,
}

#[derive(Clone, PartialEq, Eq)]
pub struct HistoryEntry {
    pub connection: ConnectionId,
    /// `None` when the user ran it.
    pub agent: Option<AgentId>,
    pub source: String,
    pub started_at: OffsetDateTime,
    /// Kept to the millisecond.
    pub took: Duration,
    pub rows: u64,
    pub outcome: RunOutcome,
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

/// A finished decision. Requests still waiting are never saved, so nothing on disk can approve one.
#[derive(Clone, PartialEq, Eq)]
pub struct Approval {
    pub id: RequestId,
    pub agent: AgentId,
    pub connection: ConnectionId,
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
    Rejected,
    Expired,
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

    /// Drops the oldest entry once 10,000 are kept.
    pub async fn record(&self, entry: HistoryEntry) -> Result<(), StoreError> {
        self.store
            .write(&[Area::History], move |scope| {
                insert_entry(scope, &entry)?;
                scope.sql.execute(
                    "delete from history where id <=
                         (select id from history order by id desc limit 1 offset ?1)",
                    [ENTRIES_KEPT],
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
                insert_approval(scope, &approval)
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
        source: row.get("source")?,
        started_at: row.get::<_, Timestamp>("started_at")?.0,
        took: row.get::<_, Millis>("took_ms")?.0,
        rows: row.get("rows")?,
        outcome: row.get::<_, Text<_>>("outcome")?.0,
    })
}

fn insert_entry(scope: &Scope<'_>, entry: &HistoryEntry) -> Result<(), StoreError> {
    scope.sql.execute(
        "insert into history
             (connection_id, agent_id, source, started_at, took_ms, rows, outcome)
         values (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            Text(entry.connection),
            entry.agent.map(Text),
            entry.source,
            Timestamp(entry.started_at),
            Millis(entry.took),
            entry.rows,
            Text(entry.outcome),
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
