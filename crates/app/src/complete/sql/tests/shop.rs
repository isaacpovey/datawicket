//! The example shop, with a second schema and names that need quotes.

use datawicket_core::catalog::{
    CompletionData, CompletionObject, Field, FunctionSignature, Index, IndexKey, ObjectDetail,
    ObjectKind, ObjectRef, PathKind, Relation, RelationSource, TypeShare,
};

const TABLES: &[(&str, &str)] = &[
    ("public.Order Notes", "Note text, order bigint"),
    (
        "public.categories",
        "id bigint, parent_id bigint, name text",
    ),
    (
        "public.customers",
        "id bigint, email text, name text, country text, created_at timestamp with time zone",
    ),
    (
        "public.line_items",
        "id bigint, order_id bigint, product_id bigint, quantity integer, unit_price numeric(12,2)",
    ),
    (
        "public.orders",
        "id bigint, customer_id bigint, store_id bigint, status order_status, \
         total numeric(12,2), currency text, stripe_charge_id text, metadata jsonb, note text, \
         placed_at timestamp with time zone, settled_at timestamp with time zone",
    ),
    (
        "public.products",
        "id bigint, sku text, name text, price numeric(12,2), active boolean",
    ),
    (
        "public.refunds",
        "id bigint, order_id bigint, amount numeric(12,2), reason text, \
         created_at timestamp with time zone",
    ),
    (
        "public.shipments",
        "id bigint, order_id bigint, carrier text, shipped_at timestamp with time zone, \
         promised_on date, delivered_at timestamp with time zone",
    ),
    (
        "public.stock",
        "store_id bigint, product_id bigint, quantity integer",
    ),
    (
        "public.stock_counts",
        "store_id bigint, product_id bigint, counted integer",
    ),
    ("public.stores", "id bigint, name text, region text"),
    (
        "billing.invoices",
        "id bigint, order_id bigint, state invoice_state, Total Due numeric(12,2)",
    ),
    ("billing.orders", "id bigint, reference text"),
];

const FOREIGN_KEYS: &[(&str, &str, &str, &str)] = &[
    ("billing.invoices", "order_id", "public.orders", "id"),
    ("public.categories", "parent_id", "public.categories", "id"),
    ("public.line_items", "order_id", "public.orders", "id"),
    ("public.line_items", "product_id", "public.products", "id"),
    ("public.orders", "customer_id", "public.customers", "id"),
    ("public.orders", "store_id", "public.stores", "id"),
    ("public.refunds", "order_id", "public.orders", "id"),
    ("public.shipments", "order_id", "public.orders", "id"),
    (
        "public.stock_counts",
        "store_id product_id",
        "public.stock",
        "store_id product_id",
    ),
];

const FUNCTIONS: &[(&str, &str, &str)] = &[
    ("cash_cmp", "money, money", "integer"),
    ("count", "", "bigint"),
    ("count", "\"any\"", "bigint"),
    (
        "date_trunc",
        "text, timestamp with time zone",
        "timestamp with time zone",
    ),
    ("generate_series", "integer, integer", "SETOF integer"),
    ("lower", "text", "text"),
    ("billing.next_reference", "", "text"),
    ("now", "", "timestamp with time zone"),
    ("sum", "numeric", "numeric"),
];

pub fn data() -> CompletionData {
    CompletionData {
        search_path: vec!["pg_catalog".to_owned(), "public".to_owned()],
        objects: TABLES
            .iter()
            .map(|(name, columns)| CompletionObject {
                object: table(name),
                fields: columns.split(", ").map(field).collect(),
                sampled_documents: None,
            })
            .collect(),
        relations: FOREIGN_KEYS
            .iter()
            .map(|(from, from_fields, to, to_fields)| Relation {
                name: format!("{from}_fkey"),
                source: RelationSource::Declared,
                from: table(from),
                from_fields: words(from_fields),
                to: table(to),
                to_fields: words(to_fields),
            })
            .collect(),
        functions: FUNCTIONS
            .iter()
            .map(|(name, arguments, returns)| FunctionSignature {
                name: (*name).to_owned(),
                arguments: (*arguments).to_owned(),
                returns: (*returns).to_owned(),
            })
            .collect(),
        own_functions: vec![],
    }
}

pub fn table(name: &str) -> ObjectRef {
    let path = ["shop"].into_iter().chain(name.split('.'));
    ObjectRef {
        kind: ObjectKind::Table,
        path: path.map(str::to_owned).collect(),
    }
}

pub fn orders_detail() -> ObjectDetail {
    ObjectDetail {
        object: table("public.orders"),
        estimated_rows: None,
        size_bytes: None,
        comment: Some("What people bought".to_owned()),
        fields: vec![],
        indexes: Some(vec![
            index("orders_pkey", &[Some("id")]),
            index(
                "orders_status_placed_idx",
                &[Some("status"), Some("placed_at")],
            ),
            index("orders_month_idx", &[None, Some("placed_at")]),
        ]),
        relations: vec![],
        constraints: vec![],
        sampled_documents: None,
    }
}

fn index(name: &str, fields: &[Option<&str>]) -> Index {
    Index {
        name: name.to_owned(),
        definition: String::new(),
        summary: String::new(),
        keys: fields
            .iter()
            .map(|it| it.map_or(IndexKey::Expression, |it| IndexKey::Field(it.to_owned())))
            .collect(),
        enforces: None,
        usable: true,
        partial: false,
        size_bytes: None,
        scans: None,
    }
}

fn words(text: &str) -> Vec<String> {
    text.split(' ').map(str::to_owned).collect()
}

fn field(column: &str) -> Field {
    let is_type = |word: &str| word.starts_with(char::is_lowercase);
    let space = column
        .match_indices(' ')
        .find(|(space, _)| is_type(&column[space + 1..]))
        .unwrap()
        .0;
    let (name, type_name) = (&column[..space], &column[space + 1..]);
    let labels: &[&str] = match type_name {
        "order_status" => &[
            "pending",
            "paid",
            "shipped",
            "settled",
            "refunded",
            "cancelled",
        ],
        "invoice_state" => &["draft", "sent", "it's lost"],
        _ => &[],
    };
    Field {
        path: vec![name.to_owned()],
        types: vec![TypeShare {
            name: type_name.to_owned(),
            share: 1.0,
        }],
        nullable: matches!(name, "note" | "settled_at"),
        default: None,
        in_primary_key: name == "id",
        presence: 1.0,
        path_kind: PathKind::OneField,
        mixed: None,
        examples: vec![],
        range: None,
        allowed_values: labels.iter().map(|label| (*label).to_owned()).collect(),
        comment: (name == "total").then(|| "With tax".to_owned()),
    }
}
