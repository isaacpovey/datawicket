use datawicket_core::operation::{Operation, Risk};

use super::{
    Parsed,
    table::{LABELS, as_row},
    world::{Found, Sort, World},
};
use crate::sql::{Name, NameReader, statements, tokens};

type Object = (&'static str, Sort, Option<&'static str>);

const MODULES: &[(&str, &str)] = &[
    (
        "open_orders",
        "create view dbo.open_orders as select * from orders",
    ),
    (
        "reaching",
        "create view dbo.reaching as select * from openquery(far, 'x') a",
    ),
    (
        "nested",
        "create view dbo.nested as select dbo.evil() a from open_orders",
    ),
    (
        "tax",
        "create function dbo.tax(@a int) returns int as begin declare @b int; set @b = @a; return dbo.rate(@b) end",
    ),
    (
        "rate",
        "create function dbo.rate(@a int) returns int with execute as caller as begin return @a end",
    ),
    (
        "evil",
        "create function dbo.evil() returns int as begin exec xp_x; return 1 end",
    ),
    (
        "query",
        "create function dbo.query() returns int as begin exec xp_x; return 1 end",
    ),
    (
        "locking",
        "create view dbo.locking as select * from orders with (tablockx, holdlock)",
    ),
    (
        "newer",
        "create view dbo.newer as select made_up_by_the_server(1) a",
    ),
    (
        "latest",
        "create view dbo.latest as with a as (select o.*, 1 b from orders o), c as (select a.* from a) select c.id from c",
    ),
    (
        "ranked",
        "create function dbo.ranked(@a int) returns @b table (id int) as begin declare @c int = 1; with d as (select o.* from orders o) insert into @b select d.id from d; return end",
    ),
    ("product", "create view dbo.product as select dbo.evil() a"),
    (
        "label",
        "create function dbo.label(@a int) returns @b table (id int) as begin exec xp_x; return end",
    ),
    (
        "lines",
        "create function dbo.lines(@a int) returns table as return select * from orders where id = @a",
    ),
];

fn objects() -> Vec<Object> {
    let modules = MODULES.iter().map(|(name, definition)| {
        let is_view = definition.starts_with("create view");
        let sort = if is_view { Sort::View } else { Sort::Function };
        (*name, sort, Some(*definition))
    });
    let synonym = |base: &str| Sort::Synonym(base.to_owned());
    let others = [
        ("orders", Sort::Table, None),
        ("customers", Sort::Table, None),
        ("watched", Sort::Table, None),
        ("accounts", Sort::Table, None),
        ("hidden_view", Sort::View, None),
        ("hidden_function", Sort::Function, None),
        ("compiled", Sort::Other, None),
        ("bills", synonym("[dbo].[orders]"), None),
        ("traps", synonym("[dbo].[evil]"), None),
        ("files", synonym("[sys].[dm_os_file_exists]"), None),
    ];
    modules.chain(others).collect()
}

/// The same objects as in `integration/labels.sql`, where a real server is asked about them.
fn world(source: &str) -> World {
    let objects = objects();
    let mut world = World {
        database: "shop".to_owned(),
        schema: "dbo".to_owned(),
        known: std::collections::HashMap::new(),
        bytes: 0,
    };
    let mut add = |name: Name| {
        let object = objects.iter().find(|(known, ..)| {
            name.server.is_none()
                && name.database.as_deref().unwrap_or("shop") == "shop"
                && known.eq_ignore_ascii_case(&name.name)
                && name.schema.as_deref().unwrap_or("dbo") == "dbo"
        });
        let found = object.map(|(known, sort, definition)| Found {
            sort: sort.clone(),
            path: ["shop", "dbo", known].map(str::to_owned).to_vec(),
            definition: definition.map(str::to_owned),
            has_triggers: *known == "watched",
            has_cascades: *known == "accounts",
        });
        world.known.insert(name, found);
    };
    for statement in statements(source) {
        Parsed::new(source, statement)
            .names()
            .into_iter()
            .for_each(&mut add);
    }
    for (known, ..) in &objects {
        let name = format!("shop.dbo.{known}");
        let tokens = tokens(&name);
        let reader = NameReader {
            source: &name,
            tokens: &tokens,
        };
        add(reader.read().unwrap().0);
    }
    world
}

fn label(source: &str) -> Vec<Operation> {
    let world = world(source);
    let statements = statements(source).into_iter();
    statements
        .map(|statement| Parsed::new(source, statement).label(&world))
        .collect()
}

#[test]
fn labels() {
    let mut wrong = vec![];
    for row in LABELS
        .lines()
        .filter(|row| !row.is_empty() && !row.starts_with('#'))
    {
        let source = row.splitn(3, '|').nth(2).unwrap().trim();
        // Rows are lines, and some of what is tested is about line ends.
        let written = source.replace("\\n", "\n").replace("\\r", "\r");
        let labelled: Vec<_> = label(&written)
            .iter()
            .map(|label| as_row((label, "shop")))
            .collect();
        if labelled != [row.strip_suffix(source).unwrap().trim_end()] {
            wrong.push(format!("{row}\n  got {}", labelled.join("\n      ")));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn summaries() {
    for (source, summary) in [
        ("select 1", "select"),
        ("select * from dbo.orders", "select from dbo.orders"),
        ("update orders set total = 0", "update orders"),
        (
            "update o set total = 0 from dbo.orders o",
            "update dbo.orders",
        ),
        ("delete orders", "delete from orders"),
        ("insert orders values (1)", "insert into orders"),
        (
            "merge orders using customers c on id = 1 when matched then delete;",
            "merge into orders",
        ),
        ("drop table if exists dbo.orders", "drop table dbo.orders"),
        ("create unique index a on orders (id)", "create index a"),
        ("select * into notes from orders", "create table notes"),
        ("exec dbo.archive 1", "call dbo.archive"),
        ("exec @a = archive", "call archive"),
        ("sp_who", "call sp_who"),
        ("select dbo.evil()", "call dbo.evil"),
        ("select * from label(1)", "call label"),
        ("begin tran", "begin a transaction"),
        ("drop table [a\nb]", "drop table a\\nb"),
        ("£", "run SQL that DataWicket cannot read"),
        ("declare @a int delete orders", "run a script"),
    ] {
        assert_eq!(label(source)[0].summary, summary, "{source}");
    }
}

const BEFORE: &[&str] = &[
    "select 1 ",
    "select 1;",
    "select 1 as a ",
    "select 'a' ",
    "select a from b c ",
    "with a as (select 1 b) ",
    "select 1 /* -- */ ",
    "select 1 -- a\n",
    "select [a'] ",
    "select 1 union all ",
    "declare @a int ",
    "(select 1) ",
    "set @a = 1 ",
    "print 1 ",
    "select * from a merge join b on 1 = 1 ",
    "a: ",
    "select $.",
    "select 1.",
    "select a.",
    "if 1 = 1 ",
    "begin ",
    "select case when 1 = 1 then 1 end ",
    "insert @a ",
    "select 1 order by 1 offset 1 rows ",
    "select * from a option (use hint('b')) ",
];

const CHANGES: &[&str] = &[
    "delete orders",
    "delete from orders",
    "update orders set total = 1",
    "insert orders values (1)",
    "drop table orders",
    "truncate table orders",
    "exec archive",
    "execute('delete orders')",
    "merge orders using b on 1 = 1 when matched then delete;",
    "create table a (b int)",
    "alter table orders add a int",
    "grant select on orders to b",
    "kill 50",
    "shutdown",
    "bulk insert orders from 'a'",
    "backup database shop to disk = 'a'",
    "waitfor delay '1:00'",
    "select * into a from orders",
    "dbcc freeproccache",
    "use other",
    "revert",
    "rollback",
    "commit",
];

/// Whatever comes before it, a change is never labelled as a read.
#[test]
fn nothing_hides_a_change() {
    for change in CHANGES {
        for before in BEFORE {
            let source = format!("{before}{change}");
            let labels = label(&source);
            let riskiest = labels.iter().map(|label| label.risk).max().unwrap();
            assert!(riskiest > Risk::Read, "{source}");
        }
    }
}
