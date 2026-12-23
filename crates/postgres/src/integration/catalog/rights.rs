use std::num::NonZeroU32;

use datawicket_core::{
    browse::{BrowseRequest, PageContent},
    catalog::ObjectKind,
    engine::{EngineError, Session},
};

use super::shop::{Shop, object, table};
use crate::integration::{on_each_version, server::Server};

on_each_version!(a_user_without_rights);

const CLERK: &str = "
create role clerk login password 'correct horse/battery';
grant select on stores to clerk;
grant select (id, name) on customers to clerk;
grant select (name) on products to clerk;
grant select on paid_orders to clerk";

/// Sees what is there, as `psql` would show it, and reads what was granted.
async fn a_user_without_rights(server: Server) {
    let shop = Shop::seed(server).await;
    shop.admin.batch_execute(CLERK).await.unwrap();
    let clerk = shop.sign_in("clerk").await;

    let everything = shop.session.catalog().await.unwrap();
    assert_eq!(clerk.catalog().await.unwrap(), everything);
    let completion = clerk.completion_data(None).await.unwrap();
    assert_eq!(
        completion,
        shop.session.completion_data(None).await.unwrap()
    );
    for hidden in [table("public", "orders"), table("billing", "orders")] {
        let detail = shop.session.describe(&hidden).await.unwrap();
        assert_eq!(clerk.describe(&hidden).await.unwrap(), detail);
        let definition = shop.session.definition(&hidden).await.unwrap();
        assert_eq!(clerk.definition(&hidden).await.unwrap(), definition);
    }

    reads_what_was_granted(clerk.as_ref()).await;
}

async fn reads_what_was_granted(clerk: &dyn Session) {
    let page = |object| BrowseRequest {
        object,
        filter: None,
        sort: None,
        after: None,
        limit: NonZeroU32::new(1).unwrap(),
    };
    let refused = clerk.browse(&page(table("public", "orders"))).await;
    assert!(
        matches!(&refused, Err(EngineError::Query { code: Some(code), .. }) if code == "42501"),
        "{refused:?}"
    );
    for (granted, columns) in [
        (table("public", "stores"), vec!["id", "name", "region"]),
        (table("public", "customers"), vec!["id", "name"]),
        (table("public", "products"), vec!["name"]),
        (
            object(ObjectKind::View, "public", "paid_orders"),
            vec!["id", "total", "status"],
        ),
    ] {
        let page = clerk.browse(&page(granted)).await.unwrap();
        let PageContent::Rows {
            columns: found,
            rows,
        } = page.content
        else {
            panic!("Postgres has no documents");
        };
        let names: Vec<_> = found.iter().map(|column| &*column.name).collect();
        assert_eq!(names, columns);
        assert_eq!(rows.len(), 1);
    }
}
