//! Which words of SQL fit where, the likeliest first.

use super::clause::Clause;

pub const STATEMENTS: &[&str] = &[
    "select",
    "insert into",
    "update",
    "delete from",
    "with",
    "explain",
    "explain analyze",
    "create",
    "alter table",
    "drop",
    "truncate",
    "begin",
    "commit",
    "rollback",
    "set",
    "show",
    "values",
    "merge into",
    "grant",
    "revoke",
    "vacuum",
    "analyze",
    "refresh materialized view",
];

pub const TABLES: &[&str] = &["select", "lateral", "only"];

pub const VALUES: &[&str] = &[
    "case",
    "not",
    "null",
    "exists",
    "distinct",
    "true",
    "false",
    "coalesce",
    "nullif",
    "cast",
    "extract",
    "interval",
    "current_date",
    "current_timestamp",
    "greatest",
    "least",
    "any",
    "all",
    "array",
    "select",
    "partition by",
    "order by",
    "default",
];

const AFTER_TABLE: &[&str] = &[
    "where",
    "join",
    "left join",
    "inner join",
    "right join",
    "full join",
    "cross join",
    "on",
    "using",
    "set",
    "values",
    "as",
    "group by",
    "order by",
    "limit",
    "select",
];

const AFTER_SELECTED: &[&str] = &["from", "as"];
const AFTER_CONDITION: &[&str] = &["and", "or"];
const AFTER_SORTED: &[&str] = &["desc", "asc", "nulls last", "nulls first"];

const AFTER_VALUE: &[&str] = &[
    "is null",
    "is not null",
    "in",
    "not in",
    "like",
    "ilike",
    "between",
    "and",
    "or",
    "as",
    "when",
    "then",
    "else",
    "end",
    "over",
    "filter",
    "is distinct from",
    "at time zone",
    "collate",
    "from",
    "where",
    "join",
    "left join",
    "group by",
    "having",
    "order by",
    "desc",
    "asc",
    "nulls last",
    "nulls first",
    "limit",
    "offset",
    "union all",
    "union",
    "except",
    "intersect",
    "returning",
    "values",
    "on conflict",
    "do nothing",
    "do update set",
    "for update",
    "window",
];

/// Words that only go on in one way.
const PAIRS: &[(&str, &[&str])] = &[
    ("group", &["by"]),
    ("order", &["by"]),
    ("partition", &["by"]),
    ("insert", &["into"]),
    ("merge", &["into"]),
    ("delete", &["from"]),
    ("inner", &["join"]),
    ("left", &["join", "outer join"]),
    ("right", &["join", "outer join"]),
    ("full", &["join", "outer join"]),
    ("outer", &["join"]),
    ("cross", &["join"]),
    ("natural", &["join"]),
    (
        "is",
        &[
            "null",
            "not null",
            "true",
            "false",
            "distinct from",
            "not distinct from",
        ],
    ),
    ("nulls", &["first", "last"]),
    ("union", &["all", "select"]),
    ("intersect", &["select"]),
    ("except", &["select"]),
    ("explain", &["analyze", "select"]),
    ("alter", &["table", "type", "view", "index", "function"]),
    (
        "drop",
        &[
            "table",
            "view",
            "index",
            "type",
            "column",
            "constraint",
            "function",
            "if exists",
        ],
    ),
    (
        "create",
        &[
            "table",
            "index",
            "view",
            "type",
            "function",
            "materialized view",
            "extension",
        ],
    ),
    ("conflict", &["do nothing", "do update set"]),
];

/// Words that have to be followed by a value.
pub const BEFORE_VALUE: &[&str] = &[
    "all",
    "and",
    "any",
    "between",
    "by",
    "case",
    "column",
    "distinct",
    "else",
    "from",
    "having",
    "ilike",
    "in",
    "like",
    "limit",
    "not",
    "offset",
    "on",
    "or",
    "over",
    "returning",
    "select",
    "set",
    "similar",
    "some",
    "then",
    "using",
    "values",
    "when",
    "where",
    "with",
];

pub fn after_word(word: &str) -> Option<&'static [&'static str]> {
    let found = PAIRS
        .iter()
        .find(|(first, _)| word.eq_ignore_ascii_case(first));
    found.map(|(_, next)| *next)
}

/// Behind something that is complete.
pub fn after(clause: Clause) -> [&'static [&'static str]; 2] {
    match clause {
        Clause::AfterTable | Clause::Table | Clause::SharedColumns => [AFTER_TABLE, &[]],
        Clause::SelectList | Clause::NewName => [AFTER_SELECTED, AFTER_VALUE],
        Clause::Condition | Clause::JoinCondition => [AFTER_CONDITION, AFTER_VALUE],
        Clause::List => [AFTER_SORTED, AFTER_VALUE],
        Clause::Start | Clause::Set | Clause::Count | Clause::Values => [&[], AFTER_VALUE],
    }
}
