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
    pub(super) fn count(self) -> Result<String, PostgresError> {
        let count = node(NodeEnum::FuncCall(Box::new(FuncCall {
            funcname: vec![tree::name("pg_catalog"), tree::name("count")],
            agg_star: true,
            funcformat: CoercionForm::CoerceExplicitCall.into(),
            ..FuncCall::default()
        })));
        tree::to_sql(self.select(vec![count]))
    }

    pub(super) fn first_rows(self, values: Vec<Node>) -> Result<String, PostgresError> {
        tree::to_sql(NodeEnum::SelectStmt(Box::new(SelectStmt {
            limit_count: Some(Box::new(tree::integer(SAMPLE_ROWS.into()))),
            limit_option: LimitOption::Count.into(),
            ..self.selected(values)
        })))
    }

    /// One new value, computed for every row.
    pub(super) fn new_value(self, value: Node) -> Result<String, PostgresError> {
        tree::to_sql(self.select(vec![value]))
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
pub(super) fn select_value(value: Node) -> Result<String, PostgresError> {
    tree::to_sql(NodeEnum::SelectStmt(Box::new(select(vec![value]))))
}

/// The value as SQL, for showing.
pub(super) fn value_text(value: Node) -> Result<String, PostgresError> {
    let sql = select_value(value)?;
    Ok(sql.trim_start_matches("SELECT ").to_owned())
}

pub(super) fn values(rows: Vec<Vec<Node>>) -> Result<String, PostgresError> {
    let rows = rows
        .into_iter()
        .map(|items| node(NodeEnum::List(List { items })))
        .collect();
    tree::to_sql(NodeEnum::SelectStmt(Box::new(SelectStmt {
        values_lists: rows,
        ..select(vec![])
    })))
}
