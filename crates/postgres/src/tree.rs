//! Building statements as trees, which the parser's own library turns into SQL. It quotes
//! names and strings the way the server's own tools do.

use pg_query::{
    DeparseOptions, Node, NodeEnum, ParserOptions,
    protobuf::{
        AConst, ColumnRef, Integer, ParseResult, RawStmt, ResTarget, String as PgString, TypeCast,
        TypeName, a_const::Val,
    },
};
use serde_json::Value as Json;

use crate::{classify::parse_one, error::PostgresError};

/// Where something was in the text it was parsed from.
const POSITIONS: &[&str] = &[
    "arg_location",
    "list_end",
    "list_start",
    "location",
    "name_location",
    "rexpr_list_end",
    "rexpr_list_start",
    "stmt_len",
    "stmt_location",
];

/// Fails when the SQL does not mean the same as the tree.
pub(crate) fn to_sql(statement: NodeEnum) -> Result<String, PostgresError> {
    let tree = only(statement);
    let sql = write(&tree)?;
    let read_back = pg_query::parse(&sql, ParserOptions::default())
        .or(Err(PostgresError::NotRebuilt))?
        .protobuf;
    match (meaning(&read_back), meaning(&tree)) {
        (Some(written), Some(meant)) if written == meant => Ok(sql),
        _ => Err(PostgresError::NotRebuilt),
    }
}

/// SQL that is only shown. It is not read back, because it may hold a value of any size and is
/// written on the UI thread.
pub(crate) fn to_shown_sql(statement: NodeEnum) -> Result<String, PostgresError> {
    write(&only(statement))
}

fn only(statement: NodeEnum) -> ParseResult {
    ParseResult {
        version: 0,
        stmts: vec![RawStmt {
            stmt: Some(Box::new(node(statement))),
            stmt_location: 0,
            stmt_len: 0,
        }],
    }
}

fn write(tree: &ParseResult) -> Result<String, PostgresError> {
    pg_query::deparse(tree, DeparseOptions::default()).or(Err(PostgresError::NotRebuilt))
}

fn meaning(tree: &ParseResult) -> Option<Json> {
    serde_json::to_value(&tree.stmts)
        .ok()
        .map(without_positions)
}

fn without_positions(tree: Json) -> Json {
    match tree {
        Json::Object(fields) => fields
            .into_iter()
            .filter(|(name, _)| !POSITIONS.contains(&name.as_str()))
            .map(|(name, value)| (name, without_positions(value)))
            .collect(),
        Json::Array(items) => items.into_iter().map(without_positions).collect(),
        Json::Null | Json::Bool(_) | Json::Number(_) | Json::String(_) => tree,
    }
}

pub(crate) fn node(node: NodeEnum) -> Node {
    Node { node: Some(node) }
}

pub(crate) fn name(name: &str) -> Node {
    node(NodeEnum::String(PgString {
        sval: name.to_owned(),
    }))
}

/// `relation.column`
pub(crate) fn column(relation: &str, column: &str) -> Node {
    column_ref(vec![name(relation), name(column)])
}

/// `column`, in a statement with a single table.
pub(crate) fn own_column(column: &str) -> Node {
    column_ref(vec![name(column)])
}

fn column_ref(fields: Vec<Node>) -> Node {
    node(NodeEnum::ColumnRef(ColumnRef {
        fields,
        location: 0,
    }))
}

pub(crate) fn null() -> Node {
    constant(None)
}

pub(crate) fn text(text: &str) -> Node {
    constant(Some(Val::Sval(PgString {
        sval: text.to_owned(),
    })))
}

pub(crate) fn integer(number: i32) -> Node {
    constant(Some(Val::Ival(Integer { ival: number })))
}

fn constant(value: Option<Val>) -> Node {
    node(NodeEnum::AConst(AConst {
        isnull: value.is_none(),
        location: 0,
        val: value,
    }))
}

/// One column that a query returns.
pub(crate) fn output(value: Node) -> Node {
    assignment("", value)
}

/// `name = value` in an update.
pub(crate) fn assignment(name: &str, value: Node) -> Node {
    node(NodeEnum::ResTarget(Box::new(ResTarget {
        name: name.to_owned(),
        indirection: vec![],
        val: Some(Box::new(value)),
        location: 0,
    })))
}

/// `type_name` is what the server's `format_type` returns.
pub(crate) fn cast(value: Node, type_name: &str) -> Result<Node, PostgresError> {
    Ok(node(NodeEnum::TypeCast(Box::new(TypeCast {
        arg: Some(Box::new(value)),
        type_name: Some(parse_type(type_name)?),
        location: 0,
    }))))
}

/// The text is only parsed, and nothing but the type is taken from it.
fn parse_type(type_name: &str) -> Result<TypeName, PostgresError> {
    let query = parse_one(&format!("select null::{type_name}"));
    let query = query.and_then(|statement| statement.stmt?.node);
    let Some(NodeEnum::SelectStmt(mut query)) = query else {
        return Err(PostgresError::NotRebuilt);
    };
    let Some(NodeEnum::ResTarget(output)) = query.target_list.pop().and_then(|output| output.node)
    else {
        return Err(PostgresError::NotRebuilt);
    };
    match output.val.and_then(|value| value.node) {
        Some(NodeEnum::TypeCast(cast)) => cast.type_name.ok_or(PostgresError::NotRebuilt),
        _ => Err(PostgresError::NotRebuilt),
    }
}

#[cfg(test)]
mod tests {
    use pg_query::protobuf::{DeleteStmt, RangeVar};

    use super::*;

    fn rebuilt(source: &str) -> Option<String> {
        to_sql(parse_one(source)?.stmt?.node?).ok()
    }

    #[test]
    fn rebuilt_sql_keeps_its_meaning() {
        for source in [
            "delete from \"drop table; --\" where \"it's\" = 'it''s'",
            "select e'a\\\\b', U&'\\0061', $$it's$$, b'01', -1, - 1, 1.50, 1e10",
            "select a and (b or c), (a, b) = (1, 2), (a - b) - c, a - (b - c), not (a = b) is null",
            "select 'x'::varchar(3), x::int[], interval '1 day', cast(a as \"My Type\")",
            "update orders set (a, b) = (select 1, 2), c = default where current of d",
            "select a[1:2], (b).c, (d.e).f[1], array[[1, 2], [3, 4]] from f",
        ] {
            let again = rebuilt(source).unwrap();
            assert_eq!(rebuilt(&again), Some(again), "{source}");
        }
    }

    #[test]
    fn sql_that_loses_a_part_of_the_tree_is_refused() {
        let delete = |persistence: &str| {
            to_sql(NodeEnum::DeleteStmt(Box::new(DeleteStmt {
                relation: Some(RangeVar {
                    relname: "orders".to_owned(),
                    inh: true,
                    relpersistence: persistence.to_owned(),
                    ..RangeVar::default()
                }),
                ..DeleteStmt::default()
            })))
        };
        assert!(delete("p").is_ok());
        assert!(delete("t").is_err());
    }

    #[test]
    fn a_type_name_is_only_a_type() {
        for type_name in [
            "numeric(12,2)",
            "timestamp(3) with time zone",
            "\"char\"",
            "\"My Shop\".\"Order; Status\"[]",
            "interval day to second(3)",
            "bit varying(5)",
        ] {
            assert!(cast(null(), type_name).is_ok(), "{type_name}");
        }
        for text in ["", "int; drop table orders", "int + 1", "int, evil()"] {
            assert!(cast(null(), text).is_err(), "{text}");
        }
    }
}
