//! Turns what changed on screen into what an engine is asked to save.

use datawicket_core::{
    catalog::{ObjectDetail, ObjectKind, ObjectRef},
    edit::{FieldChange, RowChange, RowEdit},
    engine::Column,
    value::Value,
};

use super::{
    changes::{Edited, RowId, Touched, is_same},
    spot::{differences, names, value_below},
};
use crate::{
    grid::{Row, is_no_value},
    tree::is_understood_in_path,
};

/// Every document has it, and it never changes.
pub const DOCUMENT_ID: &str = "_id";

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum CannotEdit {
    #[error("What the rows are made of is not known yet.")]
    NotDescribed,
    #[error("This table has no primary key, so there is no safe way to say which row to change.")]
    NoKey,
    #[error("Rows can only be changed in the table they come from.")]
    NotATable,
}

/// The fields that tell one row from all others.
pub fn key_fields(detail: &ObjectDetail) -> Result<Vec<String>, CannotEdit> {
    match detail.object.kind {
        ObjectKind::Collection => Ok(vec![DOCUMENT_ID.to_owned()]),
        ObjectKind::Table => {
            let key = detail.fields.iter().filter(|field| field.in_primary_key);
            let key: Vec<_> = key.filter_map(|it| it.path.first().cloned()).collect();
            match key.is_empty() {
                true => Err(CannotEdit::NoKey),
                false => Ok(key),
            }
        }
        ObjectKind::View
        | ObjectKind::MaterializedView
        | ObjectKind::Database
        | ObjectKind::Schema
        | ObjectKind::Function
        | ObjectKind::Type => Err(CannotEdit::NotATable),
    }
}

/// Where the rows are from, and how to tell them apart.
#[derive(Debug, Clone, Copy)]
pub struct Rows<'a> {
    pub object: &'a ObjectRef,
    pub key: &'a [String],
    /// `None` when each row is a document.
    pub columns: Option<&'a [Column]>,
}

type Named = Vec<(String, Value)>;

impl Rows<'_> {
    /// Everything that is not saved yet, in the order to save it in. What is deleted goes first,
    /// because a new row can take its place.
    pub fn edits(&self, edited: &Edited) -> Vec<(RowId, RowEdit)> {
        let mut unsaved: Vec<_> = edited.unsaved().collect();
        unsaved.sort_by_key(|id| (!edited.is_deleted(*id), matches!(id, RowId::New(_)), *id));
        let edit = |id| {
            let change = match id {
                RowId::New(position) => RowChange::Insert {
                    fields: self.given(edited.new.get(position)?),
                },
                RowId::Loaded(position) => self.change(edited.touched.get(&position)?),
            };
            let object = self.object.clone();
            Some((id, RowEdit { object, change }))
        };
        unsaved.into_iter().filter_map(edit).collect()
    }

    fn change(&self, Touched { before, after }: &Touched) -> RowChange {
        let key = self.key_of(before);
        let Some(after) = after else {
            let before = self.given(before);
            return RowChange::Delete { key, before };
        };
        match self.changed_fields((before, after)) {
            Some(fields) => RowChange::Update { key, fields },
            None => RowChange::Replace {
                key,
                before: self.given(before),
                after: self.given(after),
            },
        }
    }

    pub fn key_of(&self, row: &[Value]) -> Named {
        let key = self.key_in(row).into_iter();
        key.map(|(name, value)| (name.clone(), value.clone()))
            .collect()
    }

    /// Whether both are versions of one row.
    pub fn have_same_key(&self, one: &[Value], other: &[Value]) -> bool {
        let (one, other) = (self.key_in(one), self.key_in(other));
        let mut pairs = one.iter().zip(&other);
        one.len() == self.key.len()
            && other.len() == self.key.len()
            && pairs.all(|(one, other)| one.0 == other.0 && is_same(one.1, other.1))
    }

    fn key_in<'r>(&'r self, row: &'r [Value]) -> Vec<(&'r String, &'r Value)> {
        let mut fields = self.fields_in(row);
        fields.retain(|(name, _)| self.key.contains(name));
        fields
    }

    /// Without what a new row leaves to the server.
    pub fn given(&self, row: &[Value]) -> Named {
        let fields = self.fields_in(row).into_iter();
        fields
            .map(|(name, value)| (name.clone(), value.clone()))
            .collect()
    }

    fn fields_in<'r>(&'r self, row: &'r [Value]) -> Vec<(&'r String, &'r Value)> {
        match (self.columns, row.first()) {
            (Some(columns), _) => {
                let cells = columns.iter().map(|column| &column.name).zip(row);
                cells.filter(|(_, value)| !is_no_value(value)).collect()
            }
            (None, Some(Value::Document(fields))) => {
                fields.iter().map(|(name, value)| (name, value)).collect()
            }
            (None, _) => Vec::new(),
        }
    }

    /// `None` when fields came, went or moved, or have a name that no update can use.
    fn changed_fields(&self, (before, after): (&Row, &Row)) -> Option<Vec<FieldChange>> {
        if let Some(columns) = self.columns {
            let cells = columns.iter().zip(before.iter().zip(after.iter()));
            let changed = cells.filter(|(_, (before, after))| !is_same(before, after));
            return Some(
                changed
                    .map(|(column, (before, after))| FieldChange {
                        path: vec![column.name.clone()],
                        before: before.clone(),
                        after: after.clone(),
                    })
                    .collect(),
            );
        }
        let (before, after) = (before.first()?, after.first()?);
        let mut places = Vec::new();
        for place in differences(before, after) {
            let understood = names(before, &place)
                .iter()
                .take_while(|name| is_understood_in_path(name))
                .count();
            places.push(place[..understood].to_vec());
        }
        places.dedup();
        let change = |place: &Vec<usize>| {
            let value_at = |value| value_below(value, place).cloned();
            (!place.is_empty()).then_some(())?;
            Some(FieldChange {
                path: names(before, place),
                before: value_at(before)?,
                after: value_at(after)?,
            })
        };
        places.iter().map(change).collect()
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;
    use crate::{data::changes::Changes, grid::no_value};

    fn orders() -> ObjectRef {
        ObjectRef {
            kind: ObjectKind::Table,
            path: vec!["shop".to_owned(), "orders".to_owned()],
        }
    }

    fn columns() -> Vec<Column> {
        let column = |name: &str| Column {
            name: name.to_owned(),
            type_name: "text".to_owned(),
        };
        vec![column("id"), column("status")]
    }

    fn row(id: i32, status: &str) -> Row {
        [Value::Int32(id), Value::Text(status.to_owned())].into()
    }

    fn named(name: &str, value: Value) -> (String, Value) {
        (name.to_owned(), value)
    }

    fn changes_of(edits: Vec<(RowId, RowEdit)>) -> Vec<RowChange> {
        edits.into_iter().map(|(_, edit)| edit.change).collect()
    }

    #[test]
    fn deletions_go_first_and_new_rows_last() {
        let (object, columns, key) = (orders(), columns(), ["id".to_owned()]);
        let rows = Rows {
            object: &object,
            key: &key,
            columns: Some(&columns),
        };
        let mut changes = Changes::default();
        changes.add([no_value(), Value::Text("new".to_owned())].into());
        changes.set(vec![(RowId::Loaded(0), row(1, "paid"), row(1, "sent"))]);
        changes.delete(&[(RowId::Loaded(4), row(5, "failed"))]);
        let edits = rows.edits(changes.now());
        let ids: Vec<_> = edits.iter().map(|(id, _)| *id).collect();
        assert_eq!(ids, [RowId::Loaded(4), RowId::Loaded(0), RowId::New(0)]);
        let text = |text: &str| Value::Text(text.to_owned());
        assert_eq!(
            changes_of(edits),
            [
                RowChange::Delete {
                    key: vec![named("id", Value::Int32(5))],
                    before: vec![
                        named("id", Value::Int32(5)),
                        named("status", text("failed")),
                    ],
                },
                RowChange::Update {
                    key: vec![named("id", Value::Int32(1))],
                    fields: vec![FieldChange {
                        path: vec!["status".to_owned()],
                        before: text("paid"),
                        after: text("sent"),
                    }],
                },
                // The server fills in the id.
                RowChange::Insert {
                    fields: vec![named("status", text("new"))],
                },
            ]
        );
        changes.mark_saved([RowId::Loaded(4), RowId::Loaded(0)]);
        assert_eq!(rows.edits(changes.now()).len(), 1);
    }

    fn cart(fields: &[(&str, Value)]) -> Row {
        let id = named(DOCUMENT_ID, Value::Int32(1));
        let fields = fields.iter().map(|(name, it)| named(name, it.clone()));
        [Value::Document([id].into_iter().chain(fields).collect())].into()
    }

    fn change_of(before: &Row, after: &Row) -> RowChange {
        let object = orders();
        let rows = Rows {
            object: &object,
            key: &[DOCUMENT_ID.to_owned()],
            columns: None,
        };
        rows.change(&Touched {
            before: before.clone(),
            after: Some(after.clone()),
        })
    }

    #[test]
    fn a_document_is_updated_field_by_field_when_it_can_be() {
        let inner = |name: &str, value| Value::Document(vec![named(name, Value::Int32(value))]);
        let updated = |change: RowChange| {
            let RowChange::Update { fields, .. } = change else {
                panic!("it is not updated field by field");
            };
            let paths = fields.into_iter().map(|it| it.path.join("/"));
            paths.collect::<BTreeSet<_>>()
        };
        for (before, after, expected) in [
            (inner("total", 1), inner("total", 2), &["price/total"][..]),
            // No path can name what is in there.
            (inner("a.b", 1), inner("a.b", 2), &["price"]),
            (inner("total", 1), inner("sum", 1), &["price"]),
        ] {
            let change = change_of(&cart(&[("price", before)]), &cart(&[("price", after)]));
            assert_eq!(
                updated(change),
                expected.iter().map(|it| (*it).to_owned()).collect()
            );
        }
        let one = Value::Int32(1);
        let two = Value::Int32(2);
        for (before, after) in [
            (cart(&[("a", one.clone())]), cart(&[])),
            (cart(&[("$a", one)]), cart(&[("$a", two)])),
        ] {
            assert!(matches!(
                change_of(&before, &after),
                RowChange::Replace { .. }
            ));
        }
    }
}
