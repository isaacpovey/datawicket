use pg_query::{
    DeparseOptions, Node, NodeEnum, ParserOptions,
    protobuf::{BoolExprType, LimitOption, ParseResult, SelectStmt, SetOperation, Token},
};

use crate::{catalog::error::CatalogError, tree};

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
        let written = pg_query::deparse(&read(typed)?, DeparseOptions::default())?;
        let sql = written
            .strip_prefix(PREFIX)
            .ok_or(CatalogError::NotOneCondition)?;
        Ok(Self {
            sql: sql.to_owned(),
        })
    }
}

fn read(typed: &str) -> Result<ParseResult, CatalogError> {
    if typed.len() > MAX_FILTER_BYTES {
        return Err(CatalogError::FilterTooLong);
    }
    let source = format!("{PREFIX}{typed}");
    let tree = pg_query::parse(&source, ParserOptions::DEFAULT)?.protobuf;
    if !is_only_a_condition(select(&tree)?) || has_parameters(&source)? {
        return Err(CatalogError::NotOneCondition);
    }
    Ok(tree)
}

fn select(tree: &ParseResult) -> Result<&SelectStmt, CatalogError> {
    let [statement] = tree.stmts.as_slice() else {
        return Err(CatalogError::NotOneCondition);
    };
    match statement.stmt.as_ref().and_then(|node| node.node.as_ref()) {
        Some(NodeEnum::SelectStmt(select)) => Ok(select),
        _ => Err(CatalogError::NotOneCondition),
    }
}

/// The conditions that must all hold for what was typed.
pub(super) fn conditions(typed: &str) -> Result<Vec<Node>, CatalogError> {
    let condition = select(&read(typed)?)?.where_clause.clone();
    let condition = condition.ok_or(CatalogError::NotOneCondition)?;
    Ok(match condition.node {
        Some(NodeEnum::BoolExpr(all)) if all.boolop() == BoolExprType::AndExpr => all.args,
        _ => vec![*condition],
    })
}

/// The text of a condition that was made here, for a filter box.
pub(super) fn written(condition: Node) -> Result<String, CatalogError> {
    let select = only_a_condition(Some(Box::new(condition)));
    let sql = tree::rebuild(NodeEnum::SelectStmt(Box::new(select)))?;
    let typed = sql.strip_prefix(PREFIX);
    Filter::parse(typed.ok_or(CatalogError::NotOneCondition)?).map(|filter| filter.sql)
}

/// Anything else, such as `union` or `limit`, would be part of the whole query.
fn is_only_a_condition(select: &SelectStmt) -> bool {
    *select == only_a_condition(select.where_clause.clone())
}

fn only_a_condition(where_clause: Option<Box<Node>>) -> SelectStmt {
    SelectStmt {
        where_clause,
        limit_option: LimitOption::Default.into(),
        op: SetOperation::SetopNone.into(),
        ..SelectStmt::default()
    }
}

/// They would take the values that say where the page starts.
fn has_parameters(source: &str) -> Result<bool, CatalogError> {
    let tokens = pg_query::scan(source)?.tokens;
    Ok(tokens
        .iter()
        .any(|token| token.token == i32::from(Token::Param)))
}
