//! Writes the filter that finds the rows with, or without, the value of a cell.

use datawicket_core::{
    browse::{Condition, FilterRequest, Test},
    value::Value,
};
use pg_query::{
    Node, NodeEnum,
    protobuf::{AExpr, AExprKind},
};

use super::filter::{MAX_FILTER_BYTES, conditions, written};
use crate::{
    catalog::error::CatalogError,
    encode::encode,
    tree::{self, node},
};

pub(crate) fn filter_source(request: &FilterRequest) -> Result<String, CatalogError> {
    let within = request.within.as_deref().map(conditions).transpose()?;
    let new = request.conditions.iter().map(condition);
    let new = new.collect::<Result<Vec<_>, _>>()?;
    if new.is_empty() {
        return Err(CatalogError::NotFilterable);
    }
    let all = within.into_iter().flatten().chain(new);
    written(tree::all_of(all.collect()))
}

fn condition(condition: &Condition) -> Result<Node, CatalogError> {
    let [column] = condition.path.as_slice() else {
        return Err(CatalogError::NotFilterable);
    };
    let column = tree::own_column(column);
    match &condition.test {
        // For a composite value, `is null` would ask whether everything in it is null
        Test::Is(Value::Null) => Ok(compare(AExprKind::AexprNotDistinct, (column, tree::null()))),
        Test::IsNot(Value::Null) => Ok(compare(AExprKind::AexprDistinct, (column, tree::null()))),
        Test::Is(value) => Ok(compare(AExprKind::AexprOp, sides(column, value)?)),
        // Unlike `<>`, this is true for null
        Test::IsNot(value) => Ok(compare(AExprKind::AexprDistinct, sides(column, value)?)),
        Test::HasType(_) => Err(CatalogError::NotFilterable),
    }
}

/// The value is always text in quotes, which the server reads as whatever type is on the other
/// side.
fn sides(column: Node, value: &Value) -> Result<(Node, Node), CatalogError> {
    let written = encode(value)?.ok_or(CatalogError::NotFilterable)?;
    if written.len() > MAX_FILTER_BYTES {
        return Err(CatalogError::FilterTooLong);
    }
    let written = tree::text(&written);
    Ok(match value {
        Value::Json(_) => (tree::cast(column, "text")?, written),
        // `point` has no `=`, the one of `box` compares areas, and the items of an array can be
        // either. As text, an `inet` is not what the server shows. `coalesce` gives what was
        // shown the type of the column, so that both become text in the same way.
        Value::Array(_) | Value::Tagged { .. } => {
            let same_type = tree::coalesce(vec![written, column.clone()]);
            (tree::cast(column, "text")?, tree::cast(same_type, "text")?)
        }
        Value::Null
        | Value::Bool(_)
        | Value::Int32(_)
        | Value::Int64(_)
        | Value::Double(_)
        | Value::Decimal(_)
        | Value::Text(_)
        | Value::Bytes(_)
        | Value::Uuid(_)
        | Value::Date(_)
        | Value::Time(_)
        | Value::Timestamp(_)
        | Value::TimestampTz(_)
        | Value::ObjectId(_)
        | Value::Document(_) => (column, written),
    })
}

fn compare(kind: AExprKind, (left, right): (Node, Node)) -> Node {
    node(NodeEnum::AExpr(Box::new(AExpr {
        kind: kind.into(),
        name: vec![tree::name("=")],
        lexpr: Some(Box::new(left)),
        rexpr: Some(Box::new(right)),
        ..AExpr::default()
    })))
}
