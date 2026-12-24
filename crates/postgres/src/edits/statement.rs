use std::collections::BTreeSet;

use datawicket_core::{
    catalog::{ObjectKind, ObjectRef},
    edit::{FieldChange, RowChange, RowEdit},
    value::Value,
};
use pg_query::{
    Node, NodeEnum,
    protobuf::{
        AExpr, AExprKind, CollateClause, DeleteStmt, InsertStmt, LimitOption, List, OverridingKind,
        ParamRef, RangeVar, ResTarget, SelectStmt, SetOperation, TypeCast, TypeName, UpdateStmt,
    },
};

use crate::{
    encode::encode,
    error::PostgresError,
    table::Table,
    tree::{self, node},
};

/// Writes the values of an edit into its statement.
pub(super) trait Values {
    fn value(&mut self, of: Field<'_>) -> Result<Node, PostgresError>;

    /// True while the column still holds exactly the value that was read from it. `=` is not
    /// enough. It calls `1.0` and `1.00` equal, and `'a'` and `'A'` in a `citext`. Types such as
    /// `json` have none, and anyone can put another one first in the search path.
    fn is_unchanged(&mut self, field: Field<'_>) -> Result<Node, PostgresError>;
}

#[derive(Clone, Copy)]
pub(super) struct Field<'a> {
    pub column: &'a str,
    pub value: &'a Value,
}

/// For showing. The server never gets this.
pub(super) struct Literals;

impl Values for Literals {
    fn value(&mut self, field: Field<'_>) -> Result<Node, PostgresError> {
        let text = encode(field.value)?;
        Ok(text.map_or_else(tree::null, |text| tree::text(&text)))
    }

    /// Compares the text where equal values can have different ones.
    fn is_unchanged(&mut self, field: Field<'_>) -> Result<Node, PostgresError> {
        let column = || tree::own_column(field.column);
        let read = self.value(field)?;
        Ok(match field.value {
            Value::Null => tree::is_null(BY_SEARCH_PATH.text(column())),
            Value::Bool(_)
            | Value::Int32(_)
            | Value::Int64(_)
            | Value::Bytes(_)
            | Value::Uuid(_)
            | Value::Date(_)
            | Value::Time(_)
            | Value::Timestamp(_)
            | Value::TimestampTz(_) => BY_SEARCH_PATH.equal((column(), read)),
            Value::Decimal(_) | Value::Json(_) => {
                BY_SEARCH_PATH.equal((BY_SEARCH_PATH.exact_text(column()), read))
            }
            // A `char(4)` loses its spaces when it becomes text.
            Value::Text(text) if !text.ends_with(' ') => {
                BY_SEARCH_PATH.equal((BY_SEARCH_PATH.exact_text(column()), read))
            }
            // Nothing here knows the type of the column, but `coalesce` gives it to the literal.
            Value::Text(_)
            | Value::Double(_)
            | Value::Array(_)
            | Value::Tagged { .. }
            | Value::ObjectId(_)
            | Value::Document(_) => {
                let read = BY_SEARCH_PATH.text(tree::coalesce(vec![read, column()]));
                BY_SEARCH_PATH.equal((BY_SEARCH_PATH.exact_text(column()), read))
            }
        })
    }
}

/// For running, with the values beside the statement.
pub(super) struct Parameters<'a> {
    pub table: &'a Table,
    pub bound: Vec<Option<String>>,
}

impl Values for Parameters<'_> {
    /// `$1::text::type`: the server reads the text the way it reads any value of the type.
    fn value(&mut self, field: Field<'_>) -> Result<Node, PostgresError> {
        let column = self
            .table
            .column(field.column)
            .ok_or(PostgresError::NotEditable(
                "a column the table does not have",
            ))?;
        self.bound.push(encode(field.value)?);
        let number = i32::try_from(self.bound.len())
            .or(Err(PostgresError::NotEditable("so many values at once")))?;
        let parameter = node(NodeEnum::ParamRef(ParamRef {
            number,
            location: 0,
        }));
        tree::cast(BUILT_IN.text(parameter), &column.base_type_name)
    }

    fn is_unchanged(&mut self, field: Field<'_>) -> Result<Node, PostgresError> {
        let now = tree::own_column(field.column);
        if *field.value == Value::Null {
            return Ok(tree::is_null(BUILT_IN.text(now)));
        }
        let read = BUILT_IN.text(self.value(field)?);
        Ok(BUILT_IN.equal((BUILT_IN.exact_text(now), read)))
    }
}

/// Where the names come from that a statement uses to compare.
struct Comparison {
    schema: Option<&'static str>,
}

/// For showing, and for the `=` of a type from an extension.
const BY_SEARCH_PATH: Comparison = Comparison { schema: None };
/// Nothing in the search path can come before these.
const BUILT_IN: Comparison = Comparison {
    schema: Some("pg_catalog"),
};

impl Comparison {
    fn name(&self, name: &str) -> Vec<Node> {
        self.schema
            .into_iter()
            .chain([name])
            .map(tree::name)
            .collect()
    }

    fn text(&self, value: Node) -> Node {
        node(NodeEnum::TypeCast(Box::new(TypeCast {
            arg: Some(Box::new(value)),
            type_name: Some(TypeName {
                names: self.name("text"),
                typemod: -1,
                ..TypeName::default()
            }),
            location: 0,
        })))
    }

    /// The text byte by byte. A column may have a collation in which different texts are equal.
    fn exact_text(&self, value: Node) -> Node {
        node(NodeEnum::CollateClause(Box::new(CollateClause {
            arg: Some(Box::new(self.text(value))),
            collname: self.name("C"),
            location: 0,
        })))
    }

    fn equal(&self, (left, right): (Node, Node)) -> Node {
        node(NodeEnum::AExpr(Box::new(AExpr {
            kind: AExprKind::AexprOp.into(),
            name: self.name("="),
            lexpr: Some(Box::new(left)),
            rexpr: Some(Box::new(right)),
            ..AExpr::default()
        })))
    }
}

pub(super) fn statement(
    edit: &RowEdit,
    values: &mut impl Values,
) -> Result<NodeEnum, PostgresError> {
    let relation = Some(relation(&edit.object)?);
    Ok(match &edit.change {
        RowChange::Insert { fields } => NodeEnum::InsertStmt(Box::new(InsertStmt {
            relation,
            cols: fields
                .iter()
                .map(|(column, _)| inserted_column(column))
                .collect(),
            select_stmt: new_row(fields, values)?,
            r#override: OverridingKind::OverridingNotSet.into(),
            ..InsertStmt::default()
        })),
        RowChange::Update { key, fields } => {
            let target_list = fields
                .iter()
                .map(|change| assignment(change, values))
                .collect::<Result<_, _>>()?;
            NodeEnum::UpdateStmt(Box::new(UpdateStmt {
                relation,
                target_list,
                where_clause: Some(Box::new(filter(key, old_values(fields)?, values)?)),
                ..UpdateStmt::default()
            }))
        }
        RowChange::Delete { key, before } => {
            let row = rest_of_row(key, before)?;
            NodeEnum::DeleteStmt(Box::new(DeleteStmt {
                relation,
                where_clause: Some(Box::new(filter(key, row, values)?)),
                ..DeleteStmt::default()
            }))
        }
        RowChange::Replace { .. } => return Err(NO_DOCUMENTS),
    })
}

fn relation(object: &ObjectRef) -> Result<RangeVar, PostgresError> {
    match (object.kind, object.path.as_slice()) {
        (ObjectKind::Table, [_, schema, table]) => Ok(RangeVar {
            schemaname: schema.clone(),
            relname: table.clone(),
            inh: true,
            relpersistence: "p".to_owned(),
            ..RangeVar::default()
        }),
        _ => Err(NOT_A_TABLE),
    }
}

pub(super) const NOT_A_TABLE: PostgresError =
    PostgresError::NotEditable("editing something that is not a table");
pub(super) const NO_DOCUMENTS: PostgresError =
    PostgresError::NotEditable("replacing a row as a whole");

fn inserted_column(name: &str) -> Node {
    node(NodeEnum::ResTarget(Box::new(ResTarget {
        name: name.to_owned(),
        ..ResTarget::default()
    })))
}

/// `values (…)`, or `None` for a row of defaults.
fn new_row(
    fields: &[(String, Value)],
    values: &mut impl Values,
) -> Result<Option<Box<Node>>, PostgresError> {
    if fields.is_empty() {
        return Ok(None);
    }
    let items = fields
        .iter()
        .map(|(column, value)| values.value(Field { column, value }))
        .collect::<Result<_, _>>()?;
    let row = SelectStmt {
        values_lists: vec![node(NodeEnum::List(List { items }))],
        limit_option: LimitOption::Default.into(),
        op: SetOperation::SetopNone.into(),
        ..SelectStmt::default()
    };
    Ok(Some(Box::new(node(NodeEnum::SelectStmt(Box::new(row))))))
}

fn assignment(change: &FieldChange, values: &mut impl Values) -> Result<Node, PostgresError> {
    let column = column(change)?;
    let value = values.value(Field {
        column,
        value: &change.after,
    })?;
    Ok(tree::assignment(column, value))
}

fn column(change: &FieldChange) -> Result<&str, PostgresError> {
    match change.path.as_slice() {
        [column] => Ok(column),
        _ => Err(PostgresError::NotEditable("editing a part of a column")),
    }
}

fn old_values(fields: &[FieldChange]) -> Result<Vec<Field<'_>>, PostgresError> {
    let old_value = |change| {
        Ok(Field {
            column: column(change)?,
            value: &change.before,
        })
    };
    fields.iter().map(old_value).collect()
}

/// What the row held besides its key.
fn rest_of_row<'a>(
    key: &[(String, Value)],
    row: &'a [(String, Value)],
) -> Result<Vec<Field<'a>>, PostgresError> {
    let (in_key, rest): (Vec<_>, Vec<_>) = row
        .iter()
        .partition(|(column, _)| key.iter().any(|(name, _)| name == column));
    if as_text(in_key)? != as_text(key)? {
        return Err(PostgresError::NotEditable(
            "deleting a row that was not shown with this key",
        ));
    }
    let field = |(column, value): &'a (String, Value)| Field { column, value };
    Ok(rest.into_iter().map(field).collect())
}

/// NaN is equal to itself here.
fn as_text<'a>(
    fields: impl IntoIterator<Item = &'a (String, Value)>,
) -> Result<BTreeSet<(&'a str, Option<String>)>, PostgresError> {
    let fields = fields.into_iter();
    fields
        .map(|(column, value)| Ok((column.as_str(), encode(value)?)))
        .collect()
}

/// One row by its key, as long as these columns are what they were.
fn filter(
    key: &[(String, Value)],
    fields: Vec<Field<'_>>,
    values: &mut impl Values,
) -> Result<Node, PostgresError> {
    if key.is_empty() {
        return Err(PostgresError::NotEditable("editing a table without a key"));
    }
    let mut conditions = vec![];
    for (column, value) in key {
        // Rows may share a null even where they must be unique.
        if *value == Value::Null {
            return Err(PostgresError::NotEditable(
                "editing a row whose key is null",
            ));
        }
        let field = Field { column, value };
        let by_value = BY_SEARCH_PATH.equal((tree::own_column(column), values.value(field)?));
        let exactly = values.is_unchanged(field)?;
        // An index only knows the `=` of its own type, which may be in any schema.
        let is_enough = by_value == exactly;
        conditions.push(by_value);
        if !is_enough {
            conditions.push(exactly);
        }
    }
    for field in fields {
        conditions.push(values.is_unchanged(field)?);
    }
    Ok(tree::all_of(conditions))
}
