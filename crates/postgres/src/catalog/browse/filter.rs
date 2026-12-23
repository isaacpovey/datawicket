use pg_query::{
    DeparseOptions, NodeEnum, ParserOptions,
    protobuf::{LimitOption, SelectStmt, SetOperation, Token},
};

use crate::catalog::error::CatalogError;

/// Room for a list of thousands of ids. A page can hold the filter twice, and a statement
/// over 128 KiB is not labelled.
pub(super) const MAX_FILTER_BYTES: usize = 48 * 1024;
const PREFIX: &str = "SELECT WHERE ";

/// One condition, written again from its parse tree, so it means what was checked.
pub(super) struct Filter {
    pub sql: String,
}

impl Filter {
    pub(super) fn parse(typed: &str) -> Result<Self, CatalogError> {
        if typed.len() > MAX_FILTER_BYTES {
            return Err(CatalogError::FilterTooLong);
        }
        let source = format!("{PREFIX}{typed}");
        let tree = pg_query::parse(&source, ParserOptions::DEFAULT)?.protobuf;
        let [statement] = tree.stmts.as_slice() else {
            return Err(CatalogError::NotOneCondition);
        };
        let node = statement.stmt.as_ref().and_then(|node| node.node.as_ref());
        let Some(NodeEnum::SelectStmt(select)) = node else {
            return Err(CatalogError::NotOneCondition);
        };
        if !is_only_a_condition(select) || has_parameters(&source)? {
            return Err(CatalogError::NotOneCondition);
        }
        let written = pg_query::deparse(&tree, DeparseOptions::default())?;
        let sql = written
            .strip_prefix(PREFIX)
            .ok_or(CatalogError::NotOneCondition)?;
        Ok(Self {
            sql: sql.to_owned(),
        })
    }
}

/// Anything else, such as `union` or `limit`, would be part of the whole query.
fn is_only_a_condition(select: &SelectStmt) -> bool {
    let condition = SelectStmt {
        where_clause: select.where_clause.clone(),
        limit_option: LimitOption::Default.into(),
        op: SetOperation::SetopNone.into(),
        ..SelectStmt::default()
    };
    *select == condition
}

/// They would take the values that say where the page starts.
fn has_parameters(source: &str) -> Result<bool, CatalogError> {
    let tokens = pg_query::scan(source)?.tokens;
    Ok(tokens
        .iter()
        .any(|token| token.token == i32::from(Token::Param)))
}
