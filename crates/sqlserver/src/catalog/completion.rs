use datawicket_core::catalog::{CompletionData, CompletionObject, FunctionSignature, ObjectRef};

use super::{
    describe::{COLUMNS, field, foreign_keys, relations_of},
    error::CatalogError,
    object::{about, find, object},
};
use crate::{
    connection::{Client, Query, Row},
    sql::quoted_if_needed,
};

const SEARCH_PATH: &str = "select isnull(schema_name(), 'dbo')";

/// Objects that can be named without their schema come first.
pub(crate) async fn completion_data(
    client: &mut Client,
    objects: Option<&[ObjectRef]>,
) -> Result<CompletionData, CatalogError> {
    let ids = match objects {
        Some(objects) => Some(ids(client, objects).await?),
        None => None,
    };
    let columns = client.rows(about(COLUMNS, ids.as_deref())).await?;
    let relations = relations_of(foreign_keys(client, ids.as_deref()).await?);
    let functions = functions(client).await?;
    let own = client.rows(Query::of(SEARCH_PATH)).await?;
    let mut search_path = own
        .iter()
        .map(|row| row.text(0))
        .collect::<Result<Vec<_>, _>>()?;
    search_path.push("dbo".to_owned());
    search_path.dedup();
    Ok(CompletionData {
        search_path,
        objects: by_object(&columns)?,
        relations,
        own_functions: functions
            .iter()
            .map(|function| function.object.clone())
            .collect(),
        functions: functions
            .into_iter()
            .map(|function| function.signature)
            .collect(),
    })
}

/// Leaves out what is not there.
async fn ids(client: &mut Client, objects: &[ObjectRef]) -> Result<Vec<i64>, CatalogError> {
    let mut ids = vec![];
    for object in objects {
        match find(client, object).await {
            Ok(found) => ids.push(found.id),
            Err(CatalogError::Missing) => {}
            Err(error) => return Err(error),
        }
    }
    Ok(ids)
}

/// The columns of one object follow each other.
fn by_object(columns: &[Row]) -> Result<Vec<CompletionObject>, CatalogError> {
    let with_ids = columns.iter().map(|row| Ok((row.integer(4)?, row)));
    let with_ids: Vec<_> = with_ids.collect::<Result<_, CatalogError>>()?;
    with_ids
        .chunk_by(|(left, _), (right, _)| left == right)
        .map(|columns| {
            Ok(CompletionObject {
                object: object(columns[0].1)?,
                fields: columns
                    .iter()
                    .map(|(_, row)| field(row))
                    .collect::<Result<_, _>>()?,
                sampled_documents: None,
            })
        })
        .collect()
}

pub(super) struct Function {
    pub object: ObjectRef,
    signature: FunctionSignature,
}

pub(super) async fn functions(client: &mut Client) -> Result<Vec<Function>, CatalogError> {
    let query = about(include_str!("sql/functions.sql"), None);
    let rows = client.rows(query).await?;
    let named = rows.iter().map(|row| Ok((object(row)?, row)));
    let named: Vec<_> = named.collect::<Result<_, CatalogError>>()?;
    let functions = named.chunk_by(|(left, _), (right, _)| left == right);
    functions.map(function).collect()
}

fn function(parameters: &[(ObjectRef, &Row)]) -> Result<Function, CatalogError> {
    let object = parameters[0].0.clone();
    let mut arguments = vec![];
    let mut returns = match &*parameters[0].1.text(3)? {
        "IF" | "TF" | "FT" => "table".to_owned(),
        _ => String::new(),
    };
    for (_, row) in parameters {
        let Some(type_name) = row.optional_text(6)? else {
            continue;
        };
        if row.optional_integer(4)? == Some(0) {
            returns = type_name;
            continue;
        }
        let output = if row.flag(7)? { " output" } else { "" };
        arguments.push(format!("{} {type_name}{output}", row.text(5)?));
    }
    let name = object
        .path
        .iter()
        .skip(1)
        .map(|part| quoted_if_needed(part));
    Ok(Function {
        signature: FunctionSignature {
            name: name.collect::<Vec<_>>().join("."),
            arguments: arguments.join(", "),
            returns,
        },
        object,
    })
}
