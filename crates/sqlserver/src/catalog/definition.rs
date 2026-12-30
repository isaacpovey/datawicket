use datawicket_core::catalog::{ObjectKind, ObjectRef};

use super::{
    describe::{COLUMNS, ForeignKey, constraint, duplicates, foreign_keys, index, index_columns},
    error::CatalogError,
    object::{about, find},
};
use crate::{
    connection::{Client, Row},
    sql::quoted,
};

const MODULE: &str = "select definition from sys.sql_modules where object_id {wanted}";

pub(crate) async fn definition(
    client: &mut Client,
    object: &ObjectRef,
) -> Result<Option<String>, CatalogError> {
    match object.kind {
        ObjectKind::Table => table(client, object).await.map(Some),
        ObjectKind::View | ObjectKind::Function => {
            let id = [find(client, object).await?.id];
            let rows = client.rows(about(MODULE, Some(&id))).await?;
            // It has none when it is encrypted, comes from an assembly, or is not for this user.
            let text = rows.first().map(|row| row.optional_text(0)).transpose()?;
            Ok(text.flatten().map(|text| format!("{}\n", text.trim_end())))
        }
        ObjectKind::Database
        | ObjectKind::Schema
        | ObjectKind::MaterializedView
        | ObjectKind::Type
        | ObjectKind::Collection => Ok(None),
    }
}

async fn table(client: &mut Client, object: &ObjectRef) -> Result<String, CatalogError> {
    let id = [find(client, object).await?.id];
    let id = Some(&id[..]);
    let columns = client.rows(about(COLUMNS, id)).await?;
    let mut parts = columns.iter().map(column).collect::<Result<Vec<_>, _>>()?;
    let checks = about(include_str!("sql/constraints.sql"), id);
    for row in &client.rows(checks).await? {
        let check = constraint(row)?;
        parts.push(named((&check.name, &check.definition)));
    }
    let mut after = vec![];
    let mut disabled = vec![];
    let indexed = index_columns(client, id).await?;
    for columns in indexed.chunk_by(|(left, _), (right, _)| left == right) {
        let rows: Vec<_> = columns.iter().map(|(_, row)| row).collect();
        let index = index((object, &rows))?;
        match key(&rows)? {
            Some(key) => parts.push(named((&index.name, &key))),
            None => after.push(index.definition),
        }
        if !index.usable {
            let (index, table) = (quoted(&index.name), name(object));
            disabled.push(format!("alter index {index} on {table} disable"));
        }
    }
    let keys = foreign_keys(client, id).await?;
    let own = keys.iter().filter(|key| key.relation.from == *object);
    parts.extend(own.map(foreign_key));
    let left_out = about(include_str!("sql/left_out.sql"), id);
    let left_out = client.rows(left_out).await?;
    let left_out = left_out.iter().map(|row| row.text(0));
    let note = note(&left_out.collect::<Result<Vec<_>, _>>()?);
    let create = format!(
        "create table {} (\n    {}\n)",
        name(object),
        parts.join(",\n    ")
    );
    let statements = [create].into_iter().chain(after).chain(disabled);
    let statements = statements.map(|statement| format!("{statement};\n"));
    Ok(note.into_iter().chain(statements).collect())
}

fn name(object: &ObjectRef) -> String {
    let parts = object.path.iter().skip(1).map(|part| quoted(part));
    parts.collect::<Vec<_>>().join(".")
}

fn named((name, definition): (&str, &str)) -> String {
    format!("constraint {} {definition}", quoted(name))
}

fn column(row: &Row) -> Result<String, CatalogError> {
    let name = quoted(&row.text(5)?);
    let made = row.optional_text(8)?.unwrap_or_default();
    if made.starts_with("as ") {
        return Ok(format!("{name} {made}"));
    }
    let null = if row.flag(7)? { "null" } else { "not null" };
    let made = match made.as_str() {
        "" => String::new(),
        identity if identity.starts_with("identity(") => format!(" {identity}"),
        default => format!(" default {default}"),
    };
    let collation = row.optional_text(13)?;
    let collation = collation.map_or_else(String::new, |name| format!(" collate {name}"));
    Ok(format!("{name} {}{collation}{made} {null}", row.text(6)?))
}

/// `None` for an index that is no constraint.
fn key(columns: &[&Row]) -> Result<Option<String>, CatalogError> {
    let Some(first) = columns.first() else {
        return Ok(None);
    };
    let kind = match (first.flag(4)?, first.flag(11)?) {
        (true, _) => "primary key",
        (false, true) => "unique",
        (false, false) => return Ok(None),
    };
    let names = columns.iter().map(|row| {
        let direction = if row.flag(8)? { " desc" } else { "" };
        Ok(format!("{}{direction}", quoted(&row.text(7)?)))
    });
    let names = names.collect::<Result<Vec<_>, CatalogError>>()?;
    Ok(Some(format!(
        "{kind} {} ({}){}",
        first.text(2)?,
        names.join(", "),
        duplicates(first)?,
    )))
}

fn foreign_key(key: &ForeignKey) -> String {
    let relation = &key.relation;
    let list = |names: &[String]| {
        let names: Vec<_> = names.iter().map(|name| quoted(name)).collect();
        names.join(", ")
    };
    let definition = format!(
        "foreign key ({}) references {} ({}){}{}",
        list(&relation.from_fields),
        name(&relation.to),
        list(&relation.to_fields),
        action(("delete", &key.on_delete)),
        action(("update", &key.on_update)),
    );
    named((&relation.name, &definition))
}

/// Empty for what the server does anyway.
fn action((change, action): (&str, &str)) -> String {
    match action {
        "no action" => String::new(),
        action => format!(" on {change} {action}"),
    }
}

/// Names in here may hold line breaks, and what follows one would no longer be a comment.
fn note(left_out: &[String]) -> Option<String> {
    let left_out = left_out.join(", ").replace(['\n', '\r'], " ");
    (!left_out.is_empty()).then(|| format!("-- Does not include: {left_out}\n"))
}
