//! Building statements as trees, which the parser's own library turns into SQL. It quotes
//! names and strings the way the server's own tools do.

use pg_query::{
    DeparseOptions, Node, NodeEnum,
    protobuf::{
        AConst, BoolExpr, BoolExprType, CoalesceExpr, ColumnRef, Integer, LimitOption, NullTest,
        NullTestType, ParseResult, RawStmt, ResTarget, SelectStmt, SetOperation,
        String as PgString, TypeCast, TypeName, a_const::Val,
    },
};
use serde_json::Value as Json;
use tokio::task::spawn_blocking;

use crate::{
    classify::{parse, parse_one},
    error::PostgresError,
};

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

/// Reads a single statement. On another thread, like [`to_sql`].
pub(crate) async fn from_sql(sql: String) -> Option<NodeEnum> {
    spawn_blocking(move || parse_one(&sql)?.stmt?.node)
        .await
        .ok()?
}

/// Fails when the SQL does not mean the same as the tree. That can take a good part of a second,
/// so it runs on another thread, where it cannot hold up the timer of whoever waits for it.
pub(crate) async fn to_sql(statement: NodeEnum) -> Result<String, PostgresError> {
    // It can only fail by panicking.
    spawn_blocking(|| rebuild(statement))
        .await
        .unwrap_or(Err(PostgresError::NotRebuilt))
}

/// Like [`to_sql`], for a statement so short that its thread can wait.
pub(crate) fn rebuild(statement: NodeEnum) -> Result<String, PostgresError> {
    let tree = only(statement);
    let sql = write(&tree)?;
    let read_back = parse(&sql).ok_or(PostgresError::NotRebuilt)?;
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

/// The name as a query has to write it, with quotes only when it needs them.
#[must_use]
pub fn written_name(name: &str) -> Option<String> {
    written_alone(own_column(name))
}

/// The text as a query has to write it.
#[must_use]
pub fn written_text(content: &str) -> Option<String> {
    written_alone(text(content))
}

/// `None` when it cannot be written, such as text with a zero byte.
fn written_alone(value: Node) -> Option<String> {
    let query = SelectStmt {
        target_list: vec![output(value)],
        limit_option: LimitOption::Default.into(),
        op: SetOperation::SetopNone.into(),
        ..SelectStmt::default()
    };
    let sql = to_shown_sql(NodeEnum::SelectStmt(Box::new(query))).ok()?;
    Some(sql.strip_prefix("SELECT ")?.to_owned())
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

pub(crate) fn column(relation: &str, column: &str) -> Node {
    column_ref(vec![name(relation), name(column)])
}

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

pub(crate) fn assignment(name: &str, value: Node) -> Node {
    node(NodeEnum::ResTarget(Box::new(ResTarget {
        name: name.to_owned(),
        indirection: vec![],
        val: Some(Box::new(value)),
        location: 0,
    })))
}

pub(crate) fn is_null(value: Node) -> Node {
    node(NodeEnum::NullTest(Box::new(NullTest {
        arg: Some(Box::new(value)),
        nulltesttype: NullTestType::IsNull.into(),
        ..NullTest::default()
    })))
}

pub(crate) fn coalesce(args: Vec<Node>) -> Node {
    node(NodeEnum::CoalesceExpr(Box::new(CoalesceExpr {
        args,
        ..CoalesceExpr::default()
    })))
}

/// One condition alone, or several with `and` between them.
pub(crate) fn all_of(conditions: Vec<Node>) -> Node {
    match <[Node; 1]>::try_from(conditions) {
        Ok([condition]) => condition,
        Err(conditions) => node(NodeEnum::BoolExpr(Box::new(BoolExpr {
            boolop: BoolExprType::AndExpr.into(),
            args: conditions,
            ..BoolExpr::default()
        }))),
    }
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
    use std::time::Duration;

    use pg_query::protobuf::{DeleteStmt, RangeVar};

    use super::*;

    fn rebuilt(source: &str) -> Option<String> {
        rebuild(parse_one(source)?.stmt?.node?).ok()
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
            rebuild(NodeEnum::DeleteStmt(Box::new(DeleteStmt {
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

    /// Either would take longer than the timer if it kept the thread to itself.
    #[tokio::test]
    async fn long_statements_do_not_hold_up_a_timer() {
        let long = format!("select 1 where 1 in ({}1)", "1, ".repeat(40_000));
        let timer = || tokio::time::sleep(Duration::from_millis(5));
        tokio::select! {
            biased;
            _ = from_sql(long.clone()) => panic!("the timer was held up"),
            () = timer() => {}
        }
        let statement = from_sql(long).await.unwrap();
        tokio::select! {
            biased;
            _ = to_sql(statement) => panic!("the timer was held up"),
            () = timer() => {}
        }
    }

    #[test]
    fn names_have_quotes_only_when_they_need_them() {
        for (name, written) in [
            ("status", "status"),
            ("placed_at", "placed_at"),
            ("name", "name"),
            ("Order", "\"Order\""),
            ("order", "\"order\""),
            ("two words", "\"two words\""),
            ("2nd", "\"2nd\""),
            ("a\"; drop table b; --", "\"a\"\"; drop table b; --\""),
            ("*", "\"*\""),
            ("straße", "\"straße\""),
        ] {
            assert_eq!(written_name(name).as_deref(), Some(written));
        }
    }

    #[test]
    fn written_text_reads_back_as_the_same_text() {
        for (content, written) in [
            ("paid", "'paid'"),
            ("it's", "'it''s'"),
            ("a\\' or 1 = 1 --", "E'a\\\\'' or 1 = 1 --'"),
        ] {
            assert_eq!(written_text(content).as_deref(), Some(written));
        }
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
