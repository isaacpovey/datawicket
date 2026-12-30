mod changed_rows;
mod new_rows;
mod shape;

use std::time::Duration;

use datawicket_core::{
    catalog::{ObjectKind, TypeShare},
    engine::{Column, Gate, Matched, Preview, PreviewColumn, PreviewRequest},
    operation::{Operation, Trait},
    value::Value,
};
use tokio::time::{Instant, timeout_at};

use self::shape::{Cell, Shape};
use crate::{
    connection::{Answer, Client, Query},
    error::{SqlServerError, during_own_query},
    label::label_one,
    sql::{Kind, Name, Token, tokens},
    table::{Sort, Table},
};

/// For the whole preview, from the moment it is asked for.
pub(crate) const TIME_LIMIT: Duration = Duration::from_secs(3);
/// How much earlier counting ends, so that the sample is still in time.
const ANSWER_TIME: Duration = Duration::from_millis(250);
const SAMPLE_ROWS: usize = 20;
/// The type of a cell that shows how a value will be made, because nobody knows it yet.
const EXPRESSION: &str = "expression";

/// Shows what an operation would change without changing anything. Only sends queries that the
/// labels call plain reads.
pub(crate) async fn preview(
    client: &mut Client,
    (request, deadline): (&PreviewRequest, Instant),
) -> Result<Preview, datawicket_core::engine::EngineError> {
    let mut previewer = Previewer {
        client,
        gate: &*request.gate,
        deadline,
    };
    let shown = previewer.preview(&request.operation).await;
    let shown = shown.map_err(|error| during_own_query(&error, TIME_LIMIT))?;
    Ok(shown.unwrap_or_else(|| Preview::without_rows(Matched::Unknown)))
}

/// Settings of a connection that decide which rows a filter finds, or how many change.
const SETTINGS: &[&str] = &[
    "ansi_defaults",
    "ansi_nulls",
    "ansi_padding",
    "ansi_warnings",
    "arithabort",
    "arithignore",
    "concat_null_yields_null",
    "datefirst",
    "dateformat",
    "fmtonly",
    "language",
    "noexec",
    "numeric_roundabort",
    "parseonly",
    "quoted_identifier",
    "rowcount",
    "showplan_all",
    "showplan_text",
    "showplan_xml",
];

pub(crate) fn may_change_settings(source: &str) -> bool {
    let tokens = tokens(source);
    let mut places = tokens.iter().enumerate();
    places.any(|(at, token)| {
        let after = tokens.get(at + 1..).unwrap_or_default();
        token.is(source, "set") && names_a_setting((source, after))
    })
}

/// `ansi_nulls, ansi_padding on`, but not `language = 'en'`, which sets a column.
fn names_a_setting((source, after): (&str, &[Token])) -> bool {
    let is_setting = |token: &Token| SETTINGS.iter().any(|name| token.is(source, name));
    let mut is_named = false;
    for listed in after.chunks(2) {
        let [name, next] = listed else {
            return false;
        };
        is_named |= is_setting(name);
        if !next.is_symbol(',') {
            return is_named && !matches!(next.kind, Kind::Symbol(_));
        }
    }
    false
}

pub(crate) fn with_other_settings(preview: Preview) -> Preview {
    let matched = match preview.matched {
        Matched::Exact(count) => Matched::Estimate(count),
        Matched::WhenCounted(_)
        | Matched::Estimate(_)
        | Matched::Unknown
        | Matched::DependsOnEarlier => preview.matched,
    };
    Preview { matched, ..preview }
}

struct Previewer<'a> {
    client: &'a mut Client,
    gate: &'a dyn Gate,
    deadline: Instant,
}

impl Previewer<'_> {
    /// `None` when nothing can be said about it.
    async fn preview(&mut self, operation: &Operation) -> Result<Option<Preview>, SqlServerError> {
        if operation.traits.contains(&Trait::NotUnderstood) {
            return Ok(None);
        }
        let Some(shape) = Shape::of(&operation.source) else {
            return Ok(None);
        };
        // The operation may come from a tab that uses another database or user. A preview of
        // some other table would be worse than none.
        if label_one(self.client, &operation.source).await? != *operation {
            return Ok(None);
        }
        // Nobody looked inside for what gives another answer each time.
        let mut objects = operation.objects.iter();
        let uses_views = objects.any(|object| object.kind != ObjectKind::Table);
        match shape {
            Shape::ChangedRows(changed) => self.changed_rows((changed, uses_views)).await,
            Shape::NewRows(new) => self.new_rows(new).await,
        }
    }

    /// `None` when changing it may do something else than it says.
    async fn table(&mut self, target: &Name) -> Result<Option<Table>, SqlServerError> {
        if target.is_temporary() || target.database.is_some() || target.server.is_some() {
            return Ok(None);
        }
        let place = (target.schema.as_deref(), &*target.name);
        let table = Table::look_up(self.client, place).await?;
        Ok(table.filter(|table| table.sort == Sort::Table))
    }

    /// `None` when it is no plain read, and so was not sent.
    async fn read(&mut self, sql: String) -> Result<Option<Answer>, SqlServerError> {
        let operation = label_one(self.client, &sql).await?;
        if !operation.is_plain_read() || operation.source != sql {
            return Ok(None);
        }
        self.gate.admit(&operation).await?;
        self.client.answer(Query::of(&sql)).await.map(Some)
    }

    /// The sample is still worth showing when this takes too long.
    async fn count(&mut self, sql: String) -> Result<Option<u64>, SqlServerError> {
        let limit = self.deadline.checked_sub(ANSWER_TIME);
        let limit = limit.unwrap_or(self.deadline);
        let Ok(answer) = timeout_at(limit, self.read(sql)).await else {
            return Ok(None);
        };
        let Some(answer) = answer? else {
            return Ok(None);
        };
        let row = answer
            .rows
            .first()
            .ok_or(SqlServerError::UnexpectedAnswer)?;
        Ok(u64::try_from(row.integer(0)?).ok())
    }
}

fn preview_columns(columns: Vec<Column>) -> Vec<PreviewColumn> {
    let columns = columns
        .into_iter()
        .map(|Column { name, type_name }| PreviewColumn {
            name,
            types: vec![TypeShare {
                name: type_name,
                share: 1.0,
            }],
        });
    columns.collect()
}

impl Cell<'_> {
    /// The value as the column will hold it, or null when nobody knows it yet.
    fn query(&self, type_name: &str) -> String {
        match self {
            // On a line of its own, because the end may be a comment.
            Self::Expression(source) => format!("convert({type_name}, ({source}\n))"),
            Self::Changing(_) | Self::Default => format!("convert({type_name}, null)"),
        }
    }

    fn shown(&self, computed: Value) -> Value {
        let text = match self {
            Self::Expression(_) => return computed,
            Self::Changing(source) => (*source).to_owned(),
            Self::Default => "default".to_owned(),
        };
        Value::Tagged {
            type_name: EXPRESSION.to_owned(),
            text,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::may_change_settings;

    #[test]
    fn only_a_setting_of_the_connection_counts() {
        for source in [
            "set rowcount 1",
            "select 1 SET ANSI_NULLS OFF",
            "set nocount, ansi_nulls on",
            "set language us_english",
        ] {
            assert!(may_change_settings(source), "{source}");
        }
        for source in [
            "update t set language = 'en'",
            "update t set rowcount += 1, language = 'en'",
            "set nocount on",
            "select language from t",
            "set",
        ] {
            assert!(!may_change_settings(source), "{source}");
        }
    }
}
