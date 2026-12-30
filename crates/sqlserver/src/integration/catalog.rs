use datawicket_core::{
    browse::PageContent,
    catalog::{Enforces, IndexKey, ObjectKind, ObjectRef},
    engine::EngineError,
    value::Value,
};

use super::{
    console::{Console, object, plain, table},
    on_each_version,
    server::{PASSWORD, Server, USER},
};

on_each_version!(
    list,
    describe,
    indexes_and_constraints,
    definitions,
    a_key_that_drops_duplicates,
    a_foreign_key_keeps_what_it_does,
    an_identity_can_be_very_large,
    what_is_off_is_said,
    completion,
    with_few_rights
);

const SHOP: &str = include_str!("shop.sql");

async fn shop(server: &Server) -> Console {
    let console = Console::open(server).await;
    console.setup(SHOP).await;
    console
}

async fn list(server: Server) {
    let console = shop(&server).await;
    let listed = console.session.catalog().await.unwrap();
    let of = |kind: ObjectKind| -> Vec<String> {
        let found = listed.iter().filter(|listed| listed.object.kind == kind);
        found
            .map(|listed| listed.object.path[1..].join("."))
            .collect()
    };
    assert!(
        listed
            .iter()
            .all(|listed| listed.object.path[0] == server.database)
    );
    assert_eq!(of(ObjectKind::Schema), ["dbo", "warehouse"]);
    assert_eq!(
        of(ObjectKind::Table),
        ["dbo.customers", "dbo.orders", "warehouse.stock"]
    );
    assert_eq!(of(ObjectKind::View), ["dbo.open_orders"]);
    assert_eq!(
        of(ObjectKind::Function),
        ["dbo.archive", "dbo.lines", "dbo.tax"]
    );
    let orders = listed
        .iter()
        .find(|listed| listed.object == table(&server, "orders"));
    let orders = orders.unwrap();
    assert_eq!(orders.estimated_rows, Some(3));
    assert!(orders.size_bytes.unwrap() > 0);
}

async fn describe(server: Server) {
    let console = shop(&server).await;
    let orders = console
        .session
        .describe(&table(&server, "orders"))
        .await
        .unwrap();
    let fields: Vec<_> = orders
        .fields
        .iter()
        .map(|field| {
            let default = field.default.as_deref().unwrap_or("");
            (
                &*field.path[0],
                &*field.types[0].name,
                field.nullable,
                default,
            )
        })
        .collect();
    assert_eq!(
        fields,
        [
            ("id", "int", false, "identity(1, 1)"),
            ("customer_id", "int", false, ""),
            ("status", "varchar(20)", false, "('open')"),
            ("total", "decimal(12, 2)", true, ""),
            ("taxed", "numeric(16, 4)", true, "as ([total]*(1.25))"),
            ("note", "nvarchar(max)", true, ""),
        ]
    );
    assert!(orders.fields[0].in_primary_key && !orders.fields[1].in_primary_key);
    assert_eq!(orders.comment.as_deref(), Some("What people bought"));
    assert_eq!(orders.fields[3].comment.as_deref(), Some("Without tax"));

    let missing = console.session.describe(&table(&server, "nowhere")).await;
    assert!(
        matches!(
            missing,
            Err(EngineError::Query { .. } | EngineError::Unsupported(_))
        ),
        "{missing:?}"
    );
    let view = object((&server, ObjectKind::View), ["dbo", "open_orders"]);
    assert_eq!(
        console.session.describe(&view).await.unwrap().fields.len(),
        2
    );
}

async fn indexes_and_constraints(server: Server) {
    let console = shop(&server).await;
    let orders = table(&server, "orders");
    let orders = console.session.describe(&orders).await.unwrap();
    let indexes = orders.indexes.unwrap();
    let names: Vec<_> = indexes.iter().map(|index| &*index.name).collect();
    assert_eq!(names, ["orders_pk", "orders_open", "orders_status"]);
    assert_eq!(indexes[0].enforces, Some(Enforces::UniqueValues));
    assert_eq!(
        indexes[1].summary,
        "([total] desc) include ([note]) where ([status]='open')"
    );
    assert!(indexes[1].partial && indexes[1].usable && !indexes[2].usable);
    let status = |name: &str| IndexKey::Field(name.to_owned());
    assert_eq!(indexes[2].keys, [status("status"), status("customer_id")]);

    let [relation] = orders.relations.as_slice() else {
        panic!("{:?}", orders.relations);
    };
    assert_eq!(
        (&relation.from, &relation.to),
        (&table(&server, "orders"), &table(&server, "customers"))
    );
    assert_eq!(
        (&relation.from_fields[..], &relation.to_fields[..]),
        (&["customer_id".to_owned()][..], &["id".to_owned()][..])
    );
    assert_eq!(orders.constraints.len(), 1);
    assert_eq!(orders.constraints[0].name, "orders_total");
}

/// Running what it wrote makes a table that is described in the same way.
async fn definitions(server: Server) {
    let console = shop(&server).await;
    for (schema, name) in [
        ("dbo", "customers"),
        ("dbo", "orders"),
        ("warehouse", "stock"),
    ] {
        let place = object((&server, ObjectKind::Table), [schema, name]);
        let source = console.session.definition(&place).await.unwrap().unwrap();
        assert_eq!(
            source.contains("Does not include"),
            name == "stock",
            "{source}"
        );
        let was = console.session.describe(&place).await.unwrap();
        console.setup("begin tran").await;
        let others = "drop view if exists dbo.open_orders;\ngo\ndrop function if exists dbo.lines;\ngo\ndrop table if exists dbo.orders";
        if name != "stock" {
            console.setup(others).await;
        }
        console
            .setup(&format!("drop table if exists [{schema}].[{name}]"))
            .await;
        console.setup(&source).await;
        console.setup("commit").await;
        let is = console.session.describe(&place).await.unwrap();
        assert_eq!(
            (was.fields.len(), was.constraints),
            (is.fields.len(), is.constraints)
        );
        let shape = |indexes: Option<Vec<datawicket_core::catalog::Index>>| -> Vec<_> {
            indexes
                .unwrap()
                .into_iter()
                .map(|index| (index.definition, index.usable))
                .collect()
        };
        assert_eq!(shape(was.indexes), shape(is.indexes));
        // The next one needs all of them.
        let everything = "drop view if exists dbo.open_orders;\ngo\ndrop function if exists dbo.lines, dbo.tax;\ngo\ndrop procedure if exists dbo.archive;\ngo\ndrop table if exists warehouse.stock, dbo.orders, dbo.customers;\ngo\ndrop schema warehouse";
        console.setup(everything).await;
        console.setup(SHOP).await;
    }
    let tax = object((&server, ObjectKind::Function), ["dbo", "tax"]);
    let source = console.session.definition(&tax).await.unwrap().unwrap();
    assert!(source.starts_with("create function tax("), "{source}");
}

async fn a_key_that_drops_duplicates(server: Server) {
    let console = Console::open(&server).await;
    let made = "create table seen (id int primary key with (ignore_dup_key = on), code int); \
                create unique index codes on seen (code) with (ignore_dup_key = on)";
    console.setup(made).await;
    let seen = table(&server, "seen");
    let source = console.session.definition(&seen).await.unwrap().unwrap();
    console.setup("drop table seen").await;
    console.setup(&source).await;
    console
        .setup("insert seen values (1, 1), (1, 2), (3, 1), (4, 4)")
        .await;
    assert_eq!(
        console.value("select count(*) from seen").await,
        Value::Int32(2)
    );
}

async fn an_identity_can_be_very_large(server: Server) {
    let console = Console::open(&server).await;
    let seed = "99999999999999999999999999999999999998";
    let made = format!("create table wide (id decimal(38, 0) identity({seed}, 1))");
    console.setup(&made).await;
    let wide = table(&server, "wide");
    let source = console.session.definition(&wide).await.unwrap().unwrap();
    assert!(source.contains(&format!("identity({seed}, 1)")), "{source}");
}

async fn what_is_off_is_said(server: Server) {
    let console = Console::open(&server).await;
    let made = "create table items (id int, constraint positive check (id > 0)); \
                alter table items nocheck constraint positive";
    console.setup(made).await;
    let items = table(&server, "items");
    let source = console.session.definition(&items).await.unwrap().unwrap();
    assert!(source.contains("that [positive] is off"), "{source}");
}

async fn a_foreign_key_keeps_what_it_does(server: Server) {
    let console = Console::open(&server).await;
    let made = "create table lists (id int primary key); create table items (id int primary key, \
                list_id int references lists on delete cascade on update set null)";
    console.setup(made).await;
    let items = table(&server, "items");
    let source = console.session.definition(&items).await.unwrap().unwrap();
    console.setup("drop table items").await;
    console.setup(&source).await;
    let change = "insert lists values (1), (2); insert items values (1, 1), (2, 2); \
                  delete lists where id = 1; update lists set id = 3 where id = 2";
    console.setup(change).await;
    let left = console.rows("select id, list_id from items").await;
    assert_eq!(left, [[Value::Int32(2), Value::Null]]);
}

async fn completion(server: Server) {
    let console = shop(&server).await;
    let all = console.session.completion_data(None).await.unwrap();
    assert_eq!(all.search_path, ["dbo"]);
    let objects: Vec<_> = all
        .objects
        .iter()
        .map(|object| object.object.path[2].as_str())
        .collect();
    assert_eq!(objects, ["customers", "open_orders", "orders", "stock"]);
    let functions = all.functions.iter();
    let functions: Vec<_> = functions
        .map(|function| {
            format!(
                "{}({}) {}",
                function.name, function.arguments, function.returns
            )
        })
        .collect();
    assert!(
        functions.contains(&"dbo.tax(@total decimal(12, 2)) decimal(12, 2)".to_owned()),
        "{functions:?}"
    );
    assert!(
        functions.contains(&"dbo.lines(@id int) table".to_owned()),
        "{functions:?}"
    );
    let some = [table(&server, "orders"), table(&server, "nowhere")];
    let some = console.session.completion_data(Some(&some)).await.unwrap();
    assert_eq!(some.objects.len(), 1);
    assert_eq!(some.objects[0].fields.len(), 6);
}

/// The catalog leaves out what this user may not see, and never fails.
async fn with_few_rights(server: Server) {
    shop(&server).await;
    let reader = format!("reader_{}", server.database);
    let admin = Console::admin(&server).await;
    admin
        .setup(&format!(
            "create login {reader} with password = '{PASSWORD}', check_policy = off;
             create user {reader} for login {reader};
             grant select on dbo.orders (id, status) to {reader}; grant select on dbo.open_orders to {reader}"
        ))
        .await;
    let mut request = plain(&server);
    request.connection.target.user = Some(reader);
    let reader = Console::connect(request).await.unwrap();
    let listed = reader.session.catalog().await.unwrap();
    let listed: Vec<ObjectRef> = listed.into_iter().map(|listed| listed.object).collect();
    assert!(listed.contains(&table(&server, "orders")));
    assert!(!listed.contains(&table(&server, "customers")));
    let orders = reader
        .session
        .describe(&table(&server, "orders"))
        .await
        .unwrap();
    assert_eq!((orders.fields.len(), orders.constraints), (6, vec![]));
    reader
        .session
        .definition(&table(&server, "orders"))
        .await
        .unwrap();
    reader.session.completion_data(None).await.unwrap();
    // `select *` would fail on the columns that are not for this user.
    let browse = datawicket_core::browse::BrowseRequest {
        object: table(&server, "orders"),
        filter: None,
        sort: None,
        after: None,
        limit: std::num::NonZeroU32::MIN,
    };
    let page = reader.session.browse(&browse).await.unwrap();
    assert!(page.next.is_some());
    let PageContent::Rows { columns, .. } = page.content else {
        panic!("SQL Server has no documents");
    };
    let names: Vec<_> = columns.iter().map(|column| &*column.name).collect();
    assert_eq!(names, ["id", "status"]);
    assert_ne!(
        reader.value("select user_name()").await,
        Value::Text(USER.to_owned())
    );
}
