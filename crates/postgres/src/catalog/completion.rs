use datawicket_core::catalog::{CompletionData, CompletionObject, FunctionSignature, ObjectRef};
use tokio_postgres::{Row, types::Type};

use super::{
    describe::{COLUMNS, FOREIGN_KEYS, field, foreign_key, owner},
    error::CatalogError,
    read::{Parameter, Query, ReadOnly, SearchPath},
};
use crate::connection::Connection;

/// Objects that can be named without their schema come first. Defaults are left out, because
/// reading them waits for every table that someone has locked.
pub(crate) async fn completion_data(
    connection: &mut Connection,
    objects: Option<&[ObjectRef]>,
) -> Result<CompletionData, CatalogError> {
    let mut read = ReadOnly::begin(connection, SearchPath::CatalogFirst).await?;
    let relations: Option<Vec<u32>> = match objects {
        Some(objects) => {
            let found = read.find_relations(objects).await?;
            Some(found.iter().map(|relation| relation.oid).collect())
        }
        None => None,
    };
    let answers = &read.answers;
    let without_defaults: [Parameter<'_>; 2] =
        [(&relations, Type::OID_ARRAY), (&false, Type::BOOL)];
    let relations: [Parameter<'_>; 1] = [(&relations, Type::OID_ARRAY)];
    let read_with = |sql, parameters| answers.rows(Query { sql, parameters });
    let answered = async {
        tokio::try_join!(
            read_with(COLUMNS, &without_defaults),
            read_with(FOREIGN_KEYS, &relations),
            read_with(include_str!("sql/signatures.sql"), &[]),
        )
    };
    let (columns, foreign_keys, functions) = read.server.wait(answered).await?;
    Ok(CompletionData {
        objects: by_object(&columns)?,
        relations: foreign_keys
            .iter()
            .map(foreign_key)
            .collect::<Result<_, _>>()?,
        functions: functions.iter().map(signature).collect::<Result<_, _>>()?,
    })
}

/// The columns of one object follow each other.
fn by_object(columns: &[Row]) -> Result<Vec<CompletionObject>, CatalogError> {
    let columns = columns
        .iter()
        .map(|row| Ok((row.try_get(11)?, row)))
        .collect::<Result<Vec<(u32, _)>, CatalogError>>()?;
    columns
        .chunk_by(|(left, _), (right, _)| left == right)
        .map(|columns| {
            let fields = columns.iter().filter_map(|(_, row)| field(row).transpose());
            Ok(CompletionObject {
                object: owner(columns[0].1)?,
                fields: fields.collect::<Result<_, _>>()?,
            })
        })
        .collect()
}

fn signature(row: &Row) -> Result<FunctionSignature, CatalogError> {
    Ok(FunctionSignature {
        name: row.try_get(0)?,
        arguments: row.try_get(1)?,
        returns: row.try_get(2)?,
    })
}
