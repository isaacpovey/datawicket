use datawicket_core::value::Value;
use pg_query::{Node, NodeEnum};
use tokio_postgres::Client;

use super::{
    queries::{Source, select_value, value_text},
    shape::Cell,
};
use crate::{
    classify::{self, Makes},
    error::PostgresError,
    table::TableColumn,
    tree,
};

/// The type of a cell that shows how a value will be made, because nobody knows it yet.
const EXPRESSION: &str = "expression";

/// What a column will hold.
pub(super) struct NewValue {
    /// Computes the value without calling anything volatile, or is null.
    pub query: Node,
    /// Shown instead when the value cannot be known.
    text: Option<String>,
    pub makes: Makes,
}

pub(super) struct Change<'a> {
    pub column: &'a TableColumn,
    pub cell: &'a Cell,
    /// The rows an expression can refer to. An `insert` has none.
    pub source: Option<Source<'a>>,
}

impl Change<'_> {
    /// Computes the value by itself, to find out whether that calls anything volatile.
    fn query(&self) -> NodeEnum {
        let (Cell::Expression(value) | Cell::PartOf(value)) = self.cell else {
            return select_value(tree::null());
        };
        match self.source {
            Some(source) => source.new_value(value.clone()),
            None => select_value(value.clone()),
        }
    }
}

impl NewValue {
    pub(super) fn unchanged(query: Node) -> Self {
        Self {
            query,
            text: None,
            makes: Makes::OneRow,
        }
    }

    /// One for each change.
    pub(super) async fn of_each(
        changes: Vec<Change<'_>>,
        client: &Client,
    ) -> Result<Vec<Self>, PostgresError> {
        let queries: Vec<_> = changes.iter().map(Change::query).collect();
        let computing = classify::computing(&queries, client).await?;
        changes
            .iter()
            .zip(computing)
            .map(|(change, computing)| {
                let (value, text) = match change.cell {
                    Cell::Expression(expression) if computing.only_reads => {
                        (expression.clone(), None)
                    }
                    Cell::Expression(unknown) | Cell::PartOf(unknown) => {
                        (tree::null(), Some(value_text(unknown.clone())?))
                    }
                    Cell::Default => (tree::null(), Some("default".to_owned())),
                };
                Ok(Self {
                    query: tree::cast(value, &change.column.type_name)?,
                    text,
                    makes: computing.makes,
                })
            })
            .collect()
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

pub(super) fn shown(computed: Vec<Value>, new: &[NewValue]) -> Vec<Value> {
    computed
        .into_iter()
        .zip(new)
        .map(|(computed, new)| new.shown(computed))
        .collect()
}
