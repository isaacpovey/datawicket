use std::collections::HashMap;

use datawicket_core::catalog::{
    Constraint, Enforces, Field, Index, IndexKey, ObjectDetail, ObjectKind, ObjectRef, PathKind,
    Relation, RelationSource, Scans, TypeShare,
};
use time::OffsetDateTime;

use super::{
    error::CatalogError,
    list::relations,
    object::{about, find},
};
use crate::{
    connection::{Client, Row},
    sql::quoted,
};

pub(super) const COLUMNS: &str = include_str!("sql/columns.sql");
/// Nearly every index is one, so that it says nothing.
const USUAL_KIND: &str = "nonclustered";
/// What the server says to a user without the right to see its state.
const NOT_ALLOWED: [u32; 4] = [229, 262, 297, 300];

pub(crate) async fn describe(
    client: &mut Client,
    object: &ObjectRef,
) -> Result<ObjectDetail, CatalogError> {
    must_have_columns(object.kind)?;
    let id = [find(client, object).await?.id];
    let id = Some(&id[..]);
    let listed = relations(client, id).await?.into_iter().next();
    let columns = client.rows(about(COLUMNS, id)).await?;
    let constraints = about(include_str!("sql/constraints.sql"), id);
    let constraints = client.rows(constraints).await?;
    let comment = client
        .rows(about(include_str!("sql/comment.sql"), id))
        .await?;
    let indexes = indexes(client, (object, id)).await?;
    Ok(ObjectDetail {
        object: object.clone(),
        estimated_rows: listed.as_ref().and_then(|listed| listed.estimated_rows),
        size_bytes: listed.as_ref().and_then(|listed| listed.size_bytes),
        comment: match comment.first() {
            Some(row) => row.optional_text(0)?,
            None => None,
        },
        fields: columns.iter().map(field).collect::<Result<_, _>>()?,
        indexes: Some(indexes),
        relations: relations_of(foreign_keys(client, id).await?),
        constraints: constraints
            .iter()
            .map(constraint)
            .collect::<Result<_, _>>()?,
        sampled_documents: None,
    })
}

fn must_have_columns(kind: ObjectKind) -> Result<(), CatalogError> {
    match kind {
        ObjectKind::Table | ObjectKind::View => Ok(()),
        ObjectKind::Database
        | ObjectKind::Schema
        | ObjectKind::MaterializedView
        | ObjectKind::Function
        | ObjectKind::Type
        | ObjectKind::Collection => Err(CatalogError::NotDescribed),
    }
}

/// From a row of `columns.sql`.
pub(super) fn field(row: &Row) -> Result<Field, CatalogError> {
    Ok(Field {
        path: vec![row.text(5)?],
        types: vec![TypeShare {
            name: row.text(6)?,
            share: 1.0,
        }],
        nullable: row.flag(7)?,
        default: row.optional_text(8)?,
        in_primary_key: row.flag(9)?,
        presence: 1.0,
        path_kind: PathKind::OneField,
        mixed: None,
        examples: vec![],
        range: None,
        allowed_values: vec![],
        comment: row.optional_text(10)?,
    })
}

/// How often each index was used. Empty for a user who may not know.
async fn usage(
    client: &mut Client,
    ids: Option<&[i64]>,
) -> Result<Option<HashMap<i64, Scans>>, CatalogError> {
    let query = about(include_str!("sql/index_usage.sql"), ids);
    let rows = match client.rows(query).await {
        Ok(rows) => rows,
        Err(error)
            if error
                .number()
                .is_some_and(|code| NOT_ALLOWED.contains(&code)) =>
        {
            return Ok(None);
        }
        Err(error) => return Err(error.into()),
    };
    let scans = rows.iter().map(|row| {
        let since = row.optional_integer(2)?;
        let scans = Scans {
            count: row.integer(1)?.unsigned_abs(),
            since: since.and_then(|since| OffsetDateTime::from_unix_timestamp(since).ok()),
        };
        Ok((row.integer(0)?, scans))
    });
    scans.collect::<Result<_, CatalogError>>().map(Some)
}

async fn indexes(
    client: &mut Client,
    (object, ids): (&ObjectRef, Option<&[i64]>),
) -> Result<Vec<Index>, CatalogError> {
    let usage = usage(client, ids).await?;
    let columns = index_columns(client, ids).await?;
    let indexes = columns.chunk_by(|(left, _), (right, _)| left == right);
    let indexes = indexes.map(|columns| {
        let id = columns[0].0;
        let rows: Vec<_> = columns.iter().map(|(_, row)| row).collect();
        let scans = usage.as_ref().map(|usage| {
            let never = Scans {
                count: 0,
                since: None,
            };
            usage.get(&id).copied().unwrap_or(never)
        });
        Ok(Index {
            scans,
            ..index((object, &rows))?
        })
    });
    indexes.collect()
}

pub(super) async fn index_columns(
    client: &mut Client,
    ids: Option<&[i64]>,
) -> Result<Vec<(i64, Row)>, CatalogError> {
    let query = about(include_str!("sql/indexes.sql"), ids);
    let rows = client.rows(query).await?.into_iter();
    rows.map(|row| Ok((row.integer(0)?, row))).collect()
}

/// Empty for what the server does anyway, which is to refuse them.
pub(super) fn duplicates(index: &Row) -> Result<&'static str, CatalogError> {
    Ok(match index.flag(13)? {
        true => " with (ignore_dup_key = on)",
        false => "",
    })
}

pub(super) fn index((object, columns): (&ObjectRef, &[&Row])) -> Result<Index, CatalogError> {
    let first = columns.first().ok_or(CatalogError::Missing)?;
    let (mut keys, mut written, mut included) = (vec![], vec![], vec![]);
    for row in columns {
        let name = row.text(7)?;
        if row.flag(9)? {
            included.push(quoted(&name));
            continue;
        }
        let direction = if row.flag(8)? { " desc" } else { "" };
        written.push(format!("{}{direction}", quoted(&name)));
        keys.push(IndexKey::Field(name));
    }
    let list = |names: &[String]| names.join(", ");
    let kind = first.text(2)?;
    // A columnstore has no order, and calls its columns included.
    let mut on = match written.is_empty() {
        true => format!("({})", list(&included)),
        false => format!("({})", list(&written)),
    };
    if !written.is_empty() && !included.is_empty() {
        on = format!("{on} include ({})", list(&included));
    }
    let filter = first.optional_text(6)?;
    if let Some(filter) = &filter {
        on = format!("{on} where {filter}");
    }
    let is_unique = first.flag(3)?;
    let unique = if is_unique { "unique " } else { "" };
    let name = first.text(1)?;
    let table = object.path.iter().skip(1).map(|part| quoted(part));
    Ok(Index {
        definition: format!(
            "create {unique}{kind} index {} on {} {on}{}",
            quoted(&name),
            table.collect::<Vec<_>>().join("."),
            duplicates(first)?,
        ),
        summary: match &*kind {
            USUAL_KIND => on,
            _ => format!("{kind} {on}"),
        },
        name,
        keys,
        enforces: is_unique.then_some(Enforces::UniqueValues),
        usable: !first.flag(5)?,
        partial: filter.is_some(),
        size_bytes: first
            .optional_integer(10)?
            .and_then(|size| size.try_into().ok()),
        scans: None,
    })
}

/// The actions are as in SQL, such as `no action`.
pub(super) struct ForeignKey {
    pub relation: Relation,
    pub on_delete: String,
    pub on_update: String,
}

pub(super) async fn foreign_keys(
    client: &mut Client,
    ids: Option<&[i64]>,
) -> Result<Vec<ForeignKey>, CatalogError> {
    let query = about(include_str!("sql/foreign_keys.sql"), ids);
    let rows = client.rows(query).await?;
    let with_ids = rows.iter().map(|row| Ok((row.integer(0)?, row)));
    let with_ids: Vec<_> = with_ids.collect::<Result<_, CatalogError>>()?;
    let keys = with_ids.chunk_by(|(left, _), (right, _)| left == right);
    keys.map(foreign_key).collect()
}

pub(super) fn relations_of(keys: Vec<ForeignKey>) -> Vec<Relation> {
    keys.into_iter().map(|key| key.relation).collect()
}

fn foreign_key(columns: &[(i64, &Row)]) -> Result<ForeignKey, CatalogError> {
    let row = columns[0].1;
    let table = |schema, name| -> Result<_, CatalogError> {
        Ok(ObjectRef {
            kind: ObjectKind::Table,
            path: vec![row.text(1)?, row.text(schema)?, row.text(name)?],
        })
    };
    let fields = |place| {
        let fields = columns.iter().map(|(_, row)| row.text(place));
        fields.collect::<Result<Vec<_>, _>>()
    };
    let relation = Relation {
        name: row.text(2)?,
        source: RelationSource::Declared,
        from: table(3, 4)?,
        from_fields: fields(5)?,
        to: table(6, 7)?,
        to_fields: fields(8)?,
    };
    // As in `SET_NULL`
    let action = |place| Ok::<_, CatalogError>(row.text(place)?.replace('_', " ").to_lowercase());
    Ok(ForeignKey {
        relation,
        on_delete: action(9)?,
        on_update: action(10)?,
    })
}

pub(super) fn constraint(row: &Row) -> Result<Constraint, CatalogError> {
    Ok(Constraint {
        name: row.text(0)?,
        definition: row.text(1)?,
    })
}
