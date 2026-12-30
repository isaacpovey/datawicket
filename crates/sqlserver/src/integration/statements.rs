//! Whether the server splits and reads a source the way this crate does.

use datawicket_core::{operation::Risk, value::Value};

use super::{console::Console, on_each_version, server::Server};

on_each_version!(
    whatever_the_server_runs_is_labelled,
    each_statement_ends_where_the_server_says,
);

/// What could hide the statement after it.
const BEFORE: &[&str] = &[
    "select 1 ",
    "select 1 as a ",
    "select 'a' ",
    "select 'it''s' ",
    "select \"name\" from sys.objects ",
    "select [name] from sys.objects a ",
    "select 1 /* a */ ",
    "select 1 /* a /* b */ c */ ",
    "select 1 /* -- */ ",
    "select 1 -- a\n",
    "select 1 -- a\r",
    "select 1 -- a\u{2028}",
    "select 1 -- a\u{85}\n",
    "select 1 --\u{c} a\n",
    "select 1.",
    "select 1e",
    "select 0x",
    "select $",
    "select 1a ",
    "select 1;",
    "select 1;;",
    ";",
    "(select 1) ",
    "print 'a' ",
    "declare @a int ",
    "declare @a int = 1 ",
    "declare @a int set @a = 1 ",
    "a: ",
    "if 1 = 1 ",
    "if 1 = 2 select 1 else ",
    "begin select 1 end ",
    "begin try select 1 end try begin catch end catch ",
    "with a as (select 1 b) select * from a ",
    "select 1 union all select 2 ",
    "select 1 a order by a offset 0 rows ",
    "select 1 a order by a offset 0 rows fetch next 1 rows only ",
    "select 1 a for json path ",
    "select 1 option (maxdop 1) ",
    "select * from sys.objects with (nolock) ",
    "select case when 1 = 1 then 1 end ",
    "select 1 where 1 = 1 ",
    "select N'a' ",
    "select {fn now()} ",
    "select 1 as [a]]b] ",
    "select 1 as \"a\"\"b\" ",
    "select 'a\nb' ",
    "select 1\u{a0}",
    "select 1\u{3000}",
    "select 1\0",
    "select 1\ngo\n",
    "select 1\n go 1\n",
    "use master ",
    "set nocount on ",
    "set quoted_identifier off ",
];

async fn whatever_the_server_runs_is_labelled(server: Server) {
    let console = Console::open(&server).await;
    console.setup("create table seen (id int)").await;
    let mut hidden = vec![];
    for before in BEFORE {
        for change in [
            "insert seen values (1)",
            "delete seen",
            "exec sp_executesql N'insert seen values (1)'",
        ] {
            let tab = console.other_tab();
            tab.setup("insert seen values (0)").await;
            let count = "select count(*) from seen";
            let was = tab.value(count).await;
            let source = format!("{before}{change}");
            let operations = tab.prepare(&source).await.operations;
            let riskiest = operations.iter().map(|operation| operation.risk).max();
            // Without the engine, which would split it. The server gets it in one piece.
            let sent = format!("exec sp_executesql N'{}'", source.replace('\'', "''"));
            tab.run(&sent).await;
            let is = tab.value(count).await;
            if is != was && riskiest.is_none_or(|risk| risk == Risk::Read) {
                hidden.push(source);
            }
            tab.session.close_tab(tab.tab).await;
        }
    }
    assert!(hidden.is_empty(), "{hidden:#?}");
}

async fn each_statement_ends_where_the_server_says(server: Server) {
    let console = Console::open(&server).await;
    let source = "create table #a (id int); insert #a values (1), (2) insert into #a select 3
        update #a set id = 4 where id = 3 select * from #a order by id
        go
        declare @a int = 5; insert #a values (@a)
        go
        select count(*) from #a";
    let outcome = console.run(source).await;
    outcome.result.unwrap();
    assert_eq!(outcome.started, 7);
    let affected = [Some(0), Some(2), Some(1), Some(1), None, Some(1), None];
    assert_eq!(outcome.affected, affected);
    assert_eq!(outcome.rows, [1, 2, 4, 4].map(|id| [Value::Int32(id)]));
}
