use datawicket_core::{
    catalog::{ObjectKind, ObjectRef},
    edit::{FieldChange, RowChange, RowEdit},
    value::Value,
};
use pg_query::{
    Node, NodeEnum,
    protobuf::{
        AExpr, AExprKind, BoolExpr, BoolExprType, CollateClause, DeleteStmt, InsertStmt,
        LimitOption, List, OverridingKind, ParamRef, RangeVar, ResTarget, SelectStmt, SetOperation,
        UpdateStmt,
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

    /// True while the column still holds the value that was read from it.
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

    fn is_unchanged(&mut self, field: Field<'_>) -> Result<Node, PostgresError> {
        let value = self.value(field)?;
        Ok(is_not_distinct(tree::own_column(field.column), value))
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
        tree::cast(tree::cast(parameter, TEXT)?, &column.base_type_name)
    }

    /// Compares the text of both. `=` would call `1.0` and `1.00` equal, and `'a'` and `'A'`
    /// in a `citext`, and types such as `json` have none.
    fn is_unchanged(&mut self, field: Field<'_>) -> Result<Node, PostgresError> {
        let before = tree::cast(self.value(field)?, TEXT)?;
        let now = tree::cast(tree::own_column(field.column), TEXT)?;
        Ok(is_not_distinct(byte_order(now), before))
    }
}

const TEXT: &str = "pg_catalog.text";

/// A column may have a collation in which different texts are equal.
fn byte_order(text: Node) -> Node {
    node(NodeEnum::CollateClause(Box::new(CollateClause {
        arg: Some(Box::new(text)),
        collname: vec![tree::name("pg_catalog"), tree::name("C")],
        location: 0,
    })))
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
                where_clause: Some(Box::new(filter(key, fields, values)?)),
                ..UpdateStmt::default()
            }))
        }
        RowChange::Delete { key } => NodeEnum::DeleteStmt(Box::new(DeleteStmt {
            relation,
            where_clause: Some(Box::new(filter(key, &[], values)?)),
            ..DeleteStmt::default()
        })),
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

/// One row by its key, as long as the columns about to change are what they were.
fn filter(
    key: &[(String, Value)],
    fields: &[FieldChange],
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
        let value = values.value(Field { column, value })?;
        conditions.push(compare((
            AExprKind::AexprOp,
            tree::own_column(column),
            value,
        )));
    }
    for change in fields {
        let column = column(change)?;
        conditions.push(values.is_unchanged(Field {
            column,
            value: &change.before,
        })?);
    }
    Ok(match <[Node; 1]>::try_from(conditions) {
        Ok([condition]) => condition,
        Err(conditions) => node(NodeEnum::BoolExpr(Box::new(BoolExpr {
            boolop: BoolExprType::AndExpr.into(),
            args: conditions,
            ..BoolExpr::default()
        }))),
    })
}

fn is_not_distinct(left: Node, right: Node) -> Node {
    compare((AExprKind::AexprNotDistinct, left, right))
}

fn compare((kind, left, right): (AExprKind, Node, Node)) -> Node {
    node(NodeEnum::AExpr(Box::new(AExpr {
        kind: kind.into(),
        name: vec![tree::name("=")],
        lexpr: Some(Box::new(left)),
        rexpr: Some(Box::new(right)),
        ..AExpr::default()
    })))
}
