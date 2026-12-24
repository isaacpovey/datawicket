use datawicket_core::{
    engine::{Column, RunSummary},
    value::Value,
};

use super::{
    outcome::{AgentResult, Changes, NamedValue, RowSet},
    size::{row_size, set_size, text_size, value_size},
};

/// The engine keeps to the agent's limits for rows. This one also covers what a script prints
/// and what the server says.
const MOST_BYTES: usize = 1024 * 1024;

/// Puts the events of a run together.
#[derive(Default)]
pub(super) struct Collector {
    result: AgentResult,
    kept: usize,
}

impl Collector {
    pub(super) fn columns(&mut self, columns: Vec<Column>) {
        if self.has_room_for(set_size(&columns)) {
            let rows = vec![];
            self.result.sets.push(RowSet { columns, rows });
        }
    }

    pub(super) fn rows(&mut self, rows: Vec<Vec<Value>>) {
        for row in rows {
            if !self.has_room_for(row_size(&row)) {
                return;
            }
            match self.result.sets.last_mut() {
                Some(set) => set.rows.push(row),
                None => self.result.sets.push(RowSet {
                    columns: vec![],
                    rows: vec![row],
                }),
            }
        }
    }

    pub(super) fn value(&mut self, (label, value): (String, Value)) {
        if self.has_room_for(value_size((&label, &value))) {
            self.result.values.push(NamedValue { label, value });
        }
    }

    pub(super) fn print(&mut self, line: String) {
        if self.has_room_for(text_size(&line)) {
            self.result.output.push(line);
        }
    }

    pub(super) fn notice(&mut self, line: String) {
        if self.has_room_for(text_size(&line)) {
            self.result.notices.push(line);
        }
    }

    /// Nothing that comes later is kept.
    pub(super) fn cut(&mut self) {
        self.result.truncated = true;
    }

    pub(super) fn into_result(self, (summary, changes): (RunSummary, Changes)) -> AgentResult {
        AgentResult {
            changes,
            truncated: summary.truncated || self.result.truncated,
            took: summary.took,
            ..self.result
        }
    }

    /// Nothing is kept after the first thing that did not fit, so rows never have a gap.
    fn has_room_for(&mut self, size: usize) -> bool {
        self.kept += size;
        self.result.truncated |= self.kept > MOST_BYTES;
        !self.result.truncated
    }
}
