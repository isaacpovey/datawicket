use datawicket_core::{
    catalog::{ObjectKind, ObjectRef},
    edit::{FieldChange, RowChange, RowEdit},
    value::Value,
};
use mssql_tds::datatypes::sqltypes::SqlType;

use crate::{encode::encode, error::SqlServerError, sql::quoted, table::Table};

pub(super) const NOT_A_TABLE: SqlServerError =
    SqlServerError::NotEditable("editing something that is not a table");
pub(super) const NO_DOCUMENTS: SqlServerError =
    SqlServerError::NotEditable("replacing a row as a whole");

/// Writes the values of an edit into its statement.
pub(super) trait Values {
    /// What a column will hold.
    fn stored(&mut self, field: Field<'_>) -> Result<String, SqlServerError>;

    /// True while the column still holds exactly the value that was read from it.
    fn is_unchanged(&mut self, field: Field<'_>) -> Result<String, SqlServerError>;

    /// What an index can look for. `None` when `is_unchanged` does.
    fn is_equal(&mut self, field: Field<'_>) -> Result<Option<String>, SqlServerError>;
}

#[derive(Clone, Copy)]
pub(super) struct Field<'a> {
    pub column: &'a str,
    pub value: &'a Value,
}

/// For showing. The server never gets this.
pub(super) struct Literals;

impl Values for Literals {
    fn stored(&mut self, field: Field<'_>) -> Result<String, SqlServerError> {
        Ok(encode(field.value)?.literal())
    }

    fn is_unchanged(&mut self, field: Field<'_>) -> Result<String, SqlServerError> {
        let column = quoted(field.column);
        if *field.value == Value::Null {
            return Ok(format!("{column} is null"));
        }
        Ok(format!("{column} = {}", self.stored(field)?))
    }

    fn is_equal(&mut self, _field: Field<'_>) -> Result<Option<String>, SqlServerError> {
        Ok(None)
    }
}

/// For running, with the values beside the statement.
pub(super) struct Parameters<'a> {
    pub table: &'a Table,
    pub bound: Vec<SqlType>,
}

impl Parameters<'_> {
    fn bind(&mut self, value: &Value) -> Result<String, SqlServerError> {
        let name = format!("@p{}", self.bound.len());
        self.bound.push(encode(value)?.parameter());
        Ok(name)
    }

    fn column(&self, name: &str) -> Result<crate::table::TableColumn, SqlServerError> {
        let column = self.table.column(name).cloned();
        column.ok_or(SqlServerError::NotEditable(
            "a column the table does not have",
        ))
    }
}

impl Values for Parameters<'_> {
    fn stored(&mut self, field: Field<'_>) -> Result<String, SqlServerError> {
        let column = self.column(field.column)?;
        if *field.value == Value::Null {
            return Ok("null".to_owned());
        }
        let parameter = self.bind(field.value)?;
        column.assigned(&parameter)
    }

    fn is_unchanged(&mut self, field: Field<'_>) -> Result<String, SqlServerError> {
        let column = self.column(field.column)?;
        if *field.value == Value::Null {
            return Ok(format!("{} is null", column.quoted()));
        }
        column.is_unchanged(&self.bind(field.value)?)
    }

    fn is_equal(&mut self, field: Field<'_>) -> Result<Option<String>, SqlServerError> {
        let column = self.column(field.column)?;
        let parameter = self.bind(field.value)?;
        let converted = column.converted(&parameter);
        Ok(Some(format!("{} = {converted}", column.quoted())))
    }
}

pub(super) fn statement(
    edit: &RowEdit,
    values: &mut impl Values,
) -> Result<String, SqlServerError> {
    let table = table(&edit.object)?;
    Ok(match &edit.change {
        RowChange::Insert { fields } if fields.is_empty() => {
            format!("insert into {table} default values")
        }
        RowChange::Insert { fields } => {
            let columns: Vec<_> = fields.iter().map(|(name, _)| quoted(name)).collect();
            let new = fields
                .iter()
                .map(|(column, value)| values.stored(Field { column, value }));
            let new = new.collect::<Result<Vec<_>, _>>()?;
            format!(
                "insert into {table} ({}) values ({})",
                columns.join(", "),
                new.join(", ")
            )
        }
        RowChange::Update { key, fields } => {
            let new = fields.iter().map(|change| {
                let column = column(change)?;
                let value = &change.after;
                Ok(format!(
                    "{} = {}",
                    quoted(column),
                    values.stored(Field { column, value })?
                ))
            });
            let new = new.collect::<Result<Vec<_>, SqlServerError>>()?;
            let old = fields.iter().map(|change| {
                Ok(Field {
                    column: column(change)?,
                    value: &change.before,
                })
            });
            let old = old.collect::<Result<Vec<_>, SqlServerError>>()?;
            let filter = filter((key, old), values)?;
            format!("update {table} set {} where {filter}", new.join(", "))
        }
        RowChange::Delete { key, before } => {
            let filter = filter((key, rest_of_row(key, before)?), values)?;
            format!("delete from {table} where {filter}")
        }
        RowChange::Replace { .. } => return Err(NO_DOCUMENTS),
    })
}

fn table(object: &ObjectRef) -> Result<String, SqlServerError> {
    match (object.kind, object.path.as_slice()) {
        (ObjectKind::Table, [_, schema, table]) => {
            Ok(format!("{}.{}", quoted(schema), quoted(table)))
        }
        _ => Err(NOT_A_TABLE),
    }
}

fn column(change: &FieldChange) -> Result<&str, SqlServerError> {
    match change.path.as_slice() {
        [column] => Ok(column),
        _ => Err(SqlServerError::NotEditable("editing a part of a column")),
    }
}

/// What the row held besides its key.
fn rest_of_row<'a>(
    key: &[(String, Value)],
    row: &'a [(String, Value)],
) -> Result<Vec<Field<'a>>, SqlServerError> {
    let is_shown = key.iter().all(|field| row.contains(field));
    if !is_shown {
        return Err(SqlServerError::NotEditable(
            "deleting a row that was not shown with this key",
        ));
    }
    let in_key = |name: &str| key.iter().any(|(column, _)| column == name);
    let rest = row.iter().filter(|(name, _)| !in_key(name));
    Ok(rest
        .map(|(column, value)| Field { column, value })
        .collect())
}

/// One row by its key, as long as these columns are what they were.
fn filter(
    (key, fields): (&[(String, Value)], Vec<Field<'_>>),
    values: &mut impl Values,
) -> Result<String, SqlServerError> {
    if key.is_empty() {
        return Err(SqlServerError::NotEditable("editing a table without a key"));
    }
    let mut conditions = vec![];
    for (column, value) in key {
        if *value == Value::Null {
            return Err(SqlServerError::NotEditable(
                "editing a row whose key is null",
            ));
        }
        let field = Field { column, value };
        conditions.extend(values.is_equal(field)?);
        conditions.push(values.is_unchanged(field)?);
    }
    for field in fields {
        conditions.push(values.is_unchanged(field)?);
    }
    Ok(conditions.join(" and "))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shown(change: RowChange) -> Result<String, SqlServerError> {
        let object = ObjectRef {
            kind: ObjectKind::Table,
            path: ["shop", "dbo", "orders"].map(str::to_owned).to_vec(),
        };
        statement(&RowEdit { object, change }, &mut Literals)
    }

    fn row(fields: &[(&str, Value)]) -> Vec<(String, Value)> {
        let fields = fields.iter();
        fields
            .map(|(name, value)| ((*name).to_owned(), value.clone()))
            .collect()
    }

    #[test]
    fn what_a_person_sees() {
        let id = || row(&[("id", Value::Int32(1))]);
        let note = |text: &str| Value::Text(text.to_owned());
        for (change, expected) in [
            (
                RowChange::Insert { fields: vec![] },
                "insert into [dbo].[orders] default values",
            ),
            (
                RowChange::Insert {
                    fields: row(&[("id", Value::Int32(1)), ("a]b", Value::Null)]),
                },
                "insert into [dbo].[orders] ([id], [a]]b]) values (1, null)",
            ),
            (
                RowChange::Update {
                    key: id(),
                    fields: vec![FieldChange {
                        path: vec!["note".to_owned()],
                        before: Value::Null,
                        after: note("it's"),
                    }],
                },
                "update [dbo].[orders] set [note] = 'it''s' where [id] = 1 and [note] is null",
            ),
            (
                RowChange::Delete {
                    key: id(),
                    before: row(&[("id", Value::Int32(1)), ("note", note("a"))]),
                },
                "delete from [dbo].[orders] where [id] = 1 and [note] = 'a'",
            ),
        ] {
            assert_eq!(shown(change).unwrap(), expected);
        }
    }

    #[test]
    fn refused_edits() {
        let id = |id| row(&[("id", Value::Int32(id))]);
        for change in [
            RowChange::Update {
                key: vec![],
                fields: vec![],
            },
            RowChange::Update {
                key: row(&[("id", Value::Null)]),
                fields: vec![],
            },
            RowChange::Delete {
                key: id(1),
                before: id(2),
            },
            RowChange::Replace {
                key: id(1),
                before: id(1),
                after: id(1),
            },
        ] {
            assert!(shown(change).is_err());
        }
    }
}
