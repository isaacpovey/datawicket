use datawicket_core::catalog::{ObjectKind, ObjectRef};

use super::error::CatalogError;
use crate::{
    connection::{Client, Query, Row},
    encode::text_parameter,
    table::with_types,
};

pub(super) struct Found {
    pub id: i64,
    pub kind: ObjectKind,
}

/// Database, schema and name.
pub(super) fn names(object: &ObjectRef) -> Result<[&str; 3], CatalogError> {
    match object.path.as_slice() {
        [database, schema, name] => Ok([database, schema, name]),
        _ => Err(CatalogError::Missing),
    }
}

/// What kind of object a `sys.objects.type` is, of those that `relations.sql` and
/// `functions.sql` list.
pub(super) fn kind(kind: &str) -> ObjectKind {
    match kind {
        "U" | "ET" => ObjectKind::Table,
        "V" => ObjectKind::View,
        _ => ObjectKind::Function,
    }
}

/// A query about one or more objects, or all of them, by their ids.
pub(super) fn about(sql: &str, ids: Option<&[i64]>) -> Query {
    let wanted = match ids {
        None => "is not null".to_owned(),
        Some([]) => "is null".to_owned(),
        Some(ids) => {
            let ids: Vec<_> = ids.iter().map(ToString::to_string).collect();
            format!("in ({})", ids.join(", "))
        }
    };
    Query::of(&with_types(sql).replace("{wanted}", &wanted))
}

/// A view that took the place of a table is another object.
pub(super) async fn find(client: &mut Client, object: &ObjectRef) -> Result<Found, CatalogError> {
    let query = Query {
        sql: include_str!("sql/find.sql").to_owned(),
        parameters: names(object)?.map(text_parameter).to_vec(),
    };
    let rows = client.rows(query).await?;
    let found = rows.first().ok_or(CatalogError::Missing)?;
    let found = Found {
        id: found.integer(0)?,
        kind: kind(&found.text(1)?),
    };
    match found.kind == object.kind {
        true => Ok(found),
        false => Err(CatalogError::Missing),
    }
}

/// Database, schema, name and kind, from the start of a row.
pub(super) fn object(row: &Row) -> Result<ObjectRef, CatalogError> {
    Ok(ObjectRef {
        kind: kind(&row.text(3)?),
        path: vec![row.text(0)?, row.text(1)?, row.text(2)?],
    })
}
