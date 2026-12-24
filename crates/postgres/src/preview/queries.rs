use pg_query::{
    Node, NodeEnum,
    protobuf::{CoercionForm, FuncCall, LimitOption, List, RangeVar, SelectStmt, SetOperation},
};

use super::SAMPLE_ROWS;
use crate::{
    error::PostgresError,
    tree::{self, node, output},
};

/// The rows that a statement changes.
#[derive(Clone, Copy)]
pub(super) struct Source<'a> {
    pub target: &'a RangeVar,
    pub filter: Option<&'a Node>,
}

impl Source<'_> {
    pub(super) async fn count(self) -> Result<String, PostgresError> {
        let count = node(NodeEnum::FuncCall(Box::new(FuncCall {
            funcname: vec![tree::name("pg_catalog"), tree::name("count")],
            agg_star: true,
            funcformat: CoercionForm::CoerceExplicitCall.into(),
            ..FuncCall::default()
        })));
        tree::to_sql(self.select(vec![count])).await
    }

    pub(super) async fn first_rows(self, values: Vec<Node>) -> Result<String, PostgresError> {
        tree::to_sql(NodeEnum::SelectStmt(Box::new(SelectStmt {
            limit_count: Some(Box::new(tree::integer(SAMPLE_ROWS.into()))),
            limit_option: LimitOption::Count.into(),
            ..self.selected(values)
        })))
        .await
    }

    /// One new value, computed for every row in the table. A copy of the filter for each value
    /// could take gigabytes.
    pub(super) fn new_value(self, value: Node) -> NodeEnum {
        let every_row = Self {
            filter: None,
            ..self
        };
        every_row.select(vec![value])
    }

    fn select(self, values: Vec<Node>) -> NodeEnum {
        NodeEnum::SelectStmt(Box::new(self.selected(values)))
    }

    fn selected(self, values: Vec<Node>) -> SelectStmt {
        SelectStmt {
            from_clause: vec![node(NodeEnum::RangeVar(self.target.clone()))],
            where_clause: self.filter.cloned().map(Box::new),
            ..select(values)
        }
    }

    /// What the statement calls the table.
    pub(super) fn alias(&self) -> &str {
        match &self.target.alias {
            Some(alias) => &alias.aliasname,
            None => &self.target.relname,
        }
    }
}

fn select(values: Vec<Node>) -> SelectStmt {
    SelectStmt {
        target_list: values.into_iter().map(output).collect(),
        limit_option: LimitOption::Default.into(),
        op: SetOperation::SetopNone.into(),
        ..SelectStmt::default()
    }
}

/// `select value`, without a table.
pub(super) fn select_value(value: Node) -> NodeEnum {
    NodeEnum::SelectStmt(Box::new(select(vec![value])))
}

/// The value as SQL, for showing.
pub(super) fn value_text(value: Node) -> Result<String, PostgresError> {
    let sql = tree::to_shown_sql(select_value(value))?;
    Ok(sql.trim_start_matches("SELECT ").to_owned())
}

pub(super) async fn values(rows: Vec<Vec<Node>>) -> Result<String, PostgresError> {
    let rows = rows
        .into_iter()
        .map(|items| node(NodeEnum::List(List { items })))
        .collect();
    tree::to_sql(NodeEnum::SelectStmt(Box::new(SelectStmt {
        values_lists: rows,
        ..select(vec![])
    })))
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_value_does_not_carry_the_filter() {
        let filter = tree::own_column("id");
        let source = Source {
            target: &RangeVar::default(),
            filter: Some(&filter),
        };
        let NodeEnum::SelectStmt(query) = source.new_value(tree::null()) else {
            panic!("a value is computed by a select");
        };
        assert_eq!(query.where_clause, None);
    }
}
