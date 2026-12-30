use std::{sync::Arc, time::Duration};

use datawicket_core::{
    engine::{Column, EngineError, RunEvent, RunSummary},
    value::Value,
};
use datawicket_runtime::ConnectionError;

use super::AskError;

/// Statements after these still run, but have no tab of their own.
pub const MOST_TABS: usize = 50;
const MOST_NOTICES: usize = 10_000;
const NOTICE_CHARACTERS: usize = 2_000;

#[derive(Debug, Default)]
pub struct Results {
    pub statements: Vec<Statement>,
    /// Every line that a script printed is one.
    pub notices: Vec<String>,
    /// How many notices there were, also when not all of them are kept.
    pub notice_count: usize,
    pub ending: Option<Ending>,
    is_past_last_tab: bool,
    /// Of the statements without a tab.
    hidden_rows: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Statement {
    /// Runs again for an export.
    pub source: Arc<String>,
    pub returned: Returned,
    /// `None` while it runs, and when it failed.
    pub took: Option<Duration>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Returned {
    Nothing,
    Changed(u64),
    Rows(u64),
}

#[derive(Debug, Clone)]
pub enum Ending {
    Finished(RunSummary),
    Cancelled,
    Failed(AskError),
}

#[derive(Debug, PartialEq)]
pub struct NewRows {
    pub statement: usize,
    /// Set when its grid has to be made first.
    pub columns: Option<Vec<Column>>,
    pub rows: Vec<Vec<Value>>,
}

impl Results {
    pub fn take(&mut self, event: RunEvent) -> Option<NewRows> {
        match event {
            RunEvent::Started { operation, .. } => {
                self.start(Arc::new(operation.source));
                None
            }
            RunEvent::Columns(columns) => {
                self.start_another_result();
                self.add(Some(columns), vec![])
            }
            RunEvent::Rows(rows) => self.add(None, rows),
            // Only scripts have them, and those are shown by `Script`.
            RunEvent::Result { .. } | RunEvent::MoreItems(_) => None,
            RunEvent::Notice(text) => {
                self.notice(&text);
                None
            }
            // One call can print a whole file.
            RunEvent::Print(text) => {
                text.split('\n').for_each(|line| self.notice(line));
                None
            }
            RunEvent::OperationDone { affected, took, .. } => {
                // All that this one returned.
                let open = self.statements.iter_mut();
                open.filter(|statement| statement.took.is_none())
                    .for_each(|statement| statement.took = Some(took));
                let statement = self.last()?;
                if let (Some(changed), Returned::Nothing) = (affected, statement.returned) {
                    statement.returned = Returned::Changed(changed);
                }
                None
            }
            RunEvent::Finished(finished) => {
                self.ending = Some(match finished {
                    Ok(summary) => Ending::Finished(summary),
                    Err(error) => Ending::from(AskError::from(error)),
                });
                None
            }
        }
    }

    fn notice(&mut self, text: &str) {
        self.notice_count += 1;
        if self.notices.len() < MOST_NOTICES {
            self.notices.push(cut(text));
        }
    }

    /// To call when nothing more comes. Without a last event nobody knows whether every row did.
    pub fn end(&mut self) -> Ending {
        self.ending
            .get_or_insert(Ending::Failed(AskError::NoAnswer))
            .clone()
    }

    pub fn has_hidden_statements(&self) -> bool {
        self.is_past_last_tab
    }

    pub fn hidden_notices(&self) -> usize {
        self.notice_count - self.notices.len()
    }

    pub fn rows(&self) -> u64 {
        let shown = self
            .statements
            .iter()
            .map(|statement| match statement.returned {
                Returned::Rows(rows) => rows,
                Returned::Nothing | Returned::Changed(_) => 0,
            });
        self.hidden_rows + shown.sum::<u64>()
    }

    /// A batch that the engine cannot split can return rows more than once.
    fn start_another_result(&mut self) {
        let last = self
            .last()
            .filter(|last| matches!(last.returned, Returned::Rows(_)));
        if let Some(source) = last.map(|last| Arc::clone(&last.source)) {
            self.start(source);
        }
    }

    fn start(&mut self, source: Arc<String>) {
        self.is_past_last_tab = self.statements.len() == MOST_TABS;
        if !self.is_past_last_tab {
            self.statements.push(Statement {
                source,
                returned: Returned::Nothing,
                took: None,
            });
        }
    }

    fn last(&mut self) -> Option<&mut Statement> {
        if self.is_past_last_tab {
            return None;
        }
        self.statements.last_mut()
    }

    fn add(&mut self, columns: Option<Vec<Column>>, rows: Vec<Vec<Value>>) -> Option<NewRows> {
        let added = u64::try_from(rows.len()).unwrap_or(u64::MAX);
        let Some(statement) = self.last() else {
            self.hidden_rows += added;
            return None;
        };
        statement.returned = match statement.returned {
            Returned::Rows(before) => Returned::Rows(before + added),
            Returned::Nothing | Returned::Changed(_) => Returned::Rows(added),
        };
        Some(NewRows {
            statement: self.statements.len() - 1,
            columns,
            rows,
        })
    }
}

impl From<AskError> for Ending {
    fn from(error: AskError) -> Self {
        if matches!(
            error,
            AskError::Connection(ConnectionError::Engine(EngineError::Cancelled))
        ) {
            Self::Cancelled
        } else {
            Self::Failed(error)
        }
    }
}

fn cut(text: &str) -> String {
    match text.char_indices().nth(NOTICE_CHARACTERS) {
        Some((end, _)) => format!("{}…", &text[..end]),
        None => text.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use datawicket_core::operation::{Operation, Risk};

    use super::*;

    fn started(source: &str) -> RunEvent {
        RunEvent::Started {
            index: 0,
            operation: Operation {
                summary: String::new(),
                source: source.to_owned(),
                risk: Risk::Read,
                objects: vec![],
                traits: BTreeSet::new(),
            },
            on: None,
        }
    }

    fn done(affected: Option<u64>) -> RunEvent {
        RunEvent::OperationDone {
            index: 0,
            affected,
            took: Duration::from_millis(3),
            returned: None,
        }
    }

    fn columns() -> Vec<Column> {
        vec![Column {
            name: "id".to_owned(),
            type_name: "int8".to_owned(),
        }]
    }

    fn rows(count: usize) -> Vec<Vec<Value>> {
        vec![vec![Value::Int64(1)]; count]
    }

    fn after(events: impl IntoIterator<Item = RunEvent>) -> Results {
        let mut results = Results::default();
        for event in events {
            results.take(event);
        }
        results
    }

    #[test]
    fn every_statement_keeps_its_own_outcome() {
        let results = after([
            started("select"),
            RunEvent::Columns(columns()),
            RunEvent::Rows(rows(2)),
            RunEvent::Rows(rows(3)),
            done(None),
            started("update"),
            done(Some(7)),
            started("select nothing"),
            RunEvent::Columns(columns()),
            done(None),
            started("set"),
            done(None),
        ]);
        let returned: Vec<_> = results
            .statements
            .iter()
            .map(|statement| (statement.source.as_str(), statement.returned))
            .collect();
        assert_eq!(
            returned,
            [
                ("select", Returned::Rows(5)),
                ("update", Returned::Changed(7)),
                ("select nothing", Returned::Rows(0)),
                ("set", Returned::Nothing),
            ]
        );
        assert_eq!(results.rows(), 5);
    }

    #[test]
    fn one_statement_can_return_rows_more_than_once() {
        let results = after([
            started("batch"),
            RunEvent::Columns(columns()),
            RunEvent::Rows(rows(2)),
            RunEvent::Columns(columns()),
            RunEvent::Rows(rows(3)),
            done(None),
        ]);
        let returned: Vec<_> = results.statements.iter().map(|one| one.returned).collect();
        assert_eq!(returned, [Returned::Rows(2), Returned::Rows(3)]);
        assert!(results.statements.iter().all(|one| one.took.is_some()));
    }

    #[test]
    fn rows_go_to_the_grid_of_the_statement_that_returned_them() {
        let mut results = after([started("one"), done(None), started("two")]);
        assert_eq!(
            results.take(RunEvent::Columns(columns())),
            Some(NewRows {
                statement: 1,
                columns: Some(columns()),
                rows: vec![],
            })
        );
        assert_eq!(
            results.take(RunEvent::Rows(rows(1))),
            Some(NewRows {
                statement: 1,
                columns: None,
                rows: rows(1),
            })
        );
    }

    #[test]
    fn a_flood_of_statements_and_notices_is_cut_short_and_says_so() {
        let results = after(
            (0..MOST_TABS + 1)
                .flat_map(|_| [started("select"), RunEvent::Columns(columns())])
                .chain([RunEvent::Rows(rows(2))])
                .chain((0..MOST_NOTICES + 300).map(|_| RunEvent::Notice("é".repeat(5_000)))),
        );
        assert_eq!(results.statements.len(), MOST_TABS);
        assert!(results.has_hidden_statements());
        assert_eq!(results.rows(), 2);
        assert_eq!(results.notices.len(), MOST_NOTICES);
        assert_eq!(results.notices[0].chars().count(), NOTICE_CHARACTERS + 1);
        assert_eq!(results.hidden_notices(), 300);
    }

    #[test]
    fn every_printed_line_counts() {
        let results = after([
            RunEvent::Print("a\n\nb".to_owned()),
            RunEvent::Print("c\n".repeat(MOST_NOTICES)),
        ]);
        assert_eq!(results.notices[..4], ["a", "", "b", "c"]);
        assert_eq!(results.notices.len(), MOST_NOTICES);
        assert_eq!(results.hidden_notices(), 4);
        let notice = after([RunEvent::Notice("a\nb".to_owned())]);
        assert_eq!(notice.notices, ["a\nb"]);
    }

    #[test]
    fn rows_without_a_last_event_stay_incomplete() {
        let mut results = after([
            started("select"),
            RunEvent::Columns(columns()),
            RunEvent::Rows(rows(2)),
        ]);
        results.end();
        assert!(matches!(
            results.ending,
            Some(Ending::Failed(AskError::NoAnswer))
        ));
    }

    #[test]
    fn a_cancelled_run_is_not_a_failure() {
        let cancelled = after([RunEvent::Finished(Err(EngineError::Cancelled))]);
        assert!(matches!(cancelled.ending, Some(Ending::Cancelled)));
        let lost = after([RunEvent::Finished(Err(EngineError::Lost))]);
        assert!(matches!(
            lost.ending,
            Some(Ending::Failed(AskError::Connection(
                ConnectionError::Engine(EngineError::Lost)
            )))
        ));
    }
}
