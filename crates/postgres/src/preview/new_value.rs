use datawicket_core::value::Value;
use pg_query::{Node, NodeEnum};
use tokio_postgres::Client;

use super::{
    queries::{Source, select_value, value_text},
    shape::Cell,
};
use crate::{classify, error::PostgresError, table::TableColumn, tree};

/// The type of a cell that shows how a value will be made, because nobody knows it yet.
const EXPRESSION: &str = "expression";

/// What a column will hold.
pub(super) struct NewValue {
    /// Computes the value without calling anything volatile, or is null.
    pub query: Node,
    /// Shown instead when the value cannot be known.
    text: Option<String>,
}

pub(super) struct Change<'a> {
    pub column: &'a TableColumn,
    pub cell: &'a Cell,
    /// The rows an expression can refer to. An `insert` has none.
    pub source: Option<Source<'a>>,
}

impl NewValue {
    pub(super) fn unchanged(query: Node) -> Self {
        Self { query, text: None }
    }

    pub(super) async fn of(change: Change<'_>, client: &Client) -> Result<Self, PostgresError> {
        let type_name = &change.column.type_name;
        let expression = match change.cell {
            Cell::Expression(expression) => expression,
            Cell::Default => return Self::text(type_name, "default".to_owned()),
            Cell::PartOf(row) => return Self::text(type_name, value_text(row.clone())?),
        };
        if !is_constant(expression) {
            let query = match change.source {
                Some(source) => source.new_value(expression.clone())?,
                None => select_value(expression.clone())?,
            };
            if classify::label_read(&query, client).await?.is_none() {
                return Self::text(type_name, value_text(expression.clone())?);
            }
        }
        Ok(Self {
            query: tree::cast(expression.clone(), type_name)?,
            text: None,
        })
    }

    fn text(type_name: &str, text: String) -> Result<Self, PostgresError> {
        Ok(Self {
            query: tree::cast(tree::null(), type_name)?,
            text: Some(text),
        })
    }

    pub(super) fn shown(&self, computed: Value) -> Value {
        match &self.text {
            Some(text) => Value::Tagged {
                type_name: EXPRESSION.to_owned(),
                text: text.clone(),
            },
            None => computed,
        }
    }
}

fn is_constant(expression: &Node) -> bool {
    matches!(expression.node, Some(NodeEnum::AConst(_)))
}

pub(super) fn shown(computed: Vec<Value>, new: &[NewValue]) -> Vec<Value> {
    computed
        .into_iter()
        .zip(new)
        .map(|(computed, new)| new.shown(computed))
        .collect()
}
