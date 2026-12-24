mod diagram;
mod facts;
mod listing;
mod schema;
mod view;

use datawicket_core::catalog::{
    Field, Index, IndexKey, ObjectDetail, ObjectKind, ObjectRef, PathKind, Relation,
    RelationSource, TypeShare,
};

fn table(name: &str) -> ObjectRef {
    ObjectRef {
        kind: ObjectKind::Table,
        path: ["shop", "public", name].map(str::to_owned).to_vec(),
    }
}

fn column(name: &str) -> Field {
    field(name, &[("bigint", 1.)])
}

/// `shipping.country` is a field in another one.
fn field(path: &str, types: &[(&str, f64)]) -> Field {
    let types = types.iter().map(|(name, share)| TypeShare {
        name: (*name).to_owned(),
        share: *share,
    });
    Field {
        path: path.split('.').map(str::to_owned).collect(),
        types: types.collect(),
        nullable: false,
        default: None,
        in_primary_key: path == "id",
        presence: 1.,
        path_kind: PathKind::OneField,
        mixed: None,
        examples: vec![],
        range: None,
        allowed_values: vec![],
        comment: None,
    }
}

fn index(name: &str, fields: &[&str]) -> Index {
    Index {
        name: name.to_owned(),
        definition: format!("create index {name}"),
        summary: format!("({})", fields.join(", ")),
        keys: fields
            .iter()
            .map(|it| IndexKey::Field((*it).to_owned()))
            .collect(),
        enforces: None,
        usable: true,
        partial: false,
        size_bytes: None,
        scans: None,
    }
}

/// From `line_items.order_id` to `orders.id`, for example. Several columns are split by commas.
fn relation(from: &str, to: &str) -> Relation {
    let end = |end: &str| {
        let (name, columns) = end.split_once('.').unwrap();
        let columns = columns.split(',').map(str::to_owned).collect();
        (table(name), columns)
    };
    let ((from, from_fields), (to, to_fields)) = (end(from), end(to));
    Relation {
        name: "relation".to_owned(),
        source: RelationSource::Declared,
        from,
        from_fields,
        to,
        to_fields,
    }
}

fn detail(object: ObjectRef, fields: Vec<Field>) -> ObjectDetail {
    ObjectDetail {
        object,
        estimated_rows: None,
        size_bytes: None,
        comment: None,
        fields,
        indexes: Some(vec![]),
        relations: vec![],
        constraints: vec![],
        sampled_documents: None,
    }
}

/// The table in the mock-up.
fn orders() -> ObjectDetail {
    let columns = ["id", "customer_id", "store_id", "status", "note"];
    ObjectDetail {
        relations: vec![
            relation("orders.customer_id", "customers.id"),
            relation("orders.store_id", "stores.id"),
            relation("line_items.order_id", "orders.id"),
            relation("shipments.order_id", "orders.id"),
            relation("refunds.order_id", "orders.id"),
        ],
        indexes: Some(vec![
            index("orders_pkey", &["id"]),
            index("orders_note", &["note"]),
        ]),
        ..detail(table("orders"), columns.map(column).to_vec())
    }
}
