//! Roughly how many bytes a result takes in memory. The limits on one result and on all that are
//! kept count with these, and something empty still takes its place in a list.

use datawicket_core::{catalog::ObjectRef, engine::Column, operation::Operation, value::Value};

use super::outcome::{AgentResult, Change, Changes, NamedValue, Outcome, RowSet};

impl Outcome {
    pub(super) fn size(&self) -> usize {
        size_of::<Self>()
            + match self {
                Self::Done(result) => result.size(),
                Self::Denied { changes, .. } => changes.size(),
                Self::StoppedPartWay { changes, needs } => changes.size() + operation_size(needs),
                Self::Failed { error, changes } => changes.size() + error.to_string().len(),
                Self::Rejected { note, .. } => note.as_ref().map_or(0, String::len),
                Self::Pending { .. } | Self::Running { .. } | Self::Expired { .. } => 0,
            }
    }
}

impl AgentResult {
    fn size(&self) -> usize {
        let sets = self.sets.iter().map(|set| {
            let rows = set.rows.iter().map(|row| row_size(row));
            set_size(&set.columns) + rows.sum::<usize>()
        });
        let values = self.values.iter();
        let values = values.map(|NamedValue { label, value }| value_size((label, value)));
        let texts = self.output.iter().chain(&self.notices);
        let texts = texts.map(|text| text_size(text));
        size_of::<Self>() + sets.chain(values).chain(texts).sum::<usize>() + self.changes.size()
    }
}

impl Changes {
    fn size(&self) -> usize {
        let listed = self.listed.iter();
        let sizes = listed.map(|change| {
            size_of::<Change>() - size_of::<Operation>() + operation_size(&change.operation)
        });
        sizes.sum()
    }
}

pub(super) fn text_size(text: &str) -> usize {
    size_of::<String>() + text.len()
}

/// Without its rows.
pub(super) fn set_size(columns: &[Column]) -> usize {
    let columns = columns.iter();
    let columns = columns
        .map(|column| size_of::<Column>() + column.name.len() + column.type_name.len())
        .sum::<usize>();
    size_of::<RowSet>() + columns
}

pub(super) fn row_size(row: &[Value]) -> usize {
    size_of::<Vec<Value>>() + row.iter().map(Value::size).sum::<usize>()
}

pub(super) fn value_size((label, value): (&str, &Value)) -> usize {
    size_of::<NamedValue>() + label.len() + value.size()
}

fn operation_size(operation: &Operation) -> usize {
    let objects = operation.objects.iter().map(|object| {
        let path = object.path.iter().map(|part| text_size(part));
        size_of::<ObjectRef>() + path.sum::<usize>()
    });
    size_of::<Operation>()
        + operation.summary.len()
        + operation.source.len()
        + objects.sum::<usize>()
}
