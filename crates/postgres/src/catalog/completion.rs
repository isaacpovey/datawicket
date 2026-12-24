use datawicket_core::catalog::{
    CompletionData, CompletionObject, FunctionSignature, ObjectKind, ObjectRef,
};
use tokio_postgres::{Row, types::Type};

use super::{
    describe::{COLUMNS, FOREIGN_KEYS, field, foreign_key, owner},
    error::CatalogError,
    list::{FUNCTIONS, named},
    read::{Parameter, Query, ReadOnly, SearchPath},
};
use crate::connection::Connection;

const SEARCH_PATH: &str = "select pg_catalog.current_schemas(false)::text[]";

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
    let any = None::<&str>;
    let every_function: [Parameter<'_>; 3] =
        [(&any, Type::TEXT), (&any, Type::TEXT), (&any, Type::TEXT)];
    let read_with = |sql, parameters| answers.rows(Query { sql, parameters });
    let answered = async {
        tokio::try_join!(
            read_with(COLUMNS, &without_defaults),
            read_with(FOREIGN_KEYS, &relations),
            read_with(include_str!("sql/signatures.sql"), &[]),
            read_with(FUNCTIONS, &every_function),
            read_with(SEARCH_PATH, &[]),
        )
    };
    let (columns, foreign_keys, functions, own_functions, search_path) =
        read.server.wait(answered).await?;
    let search_path = search_path.first().map(|row| row.try_get(0)).transpose()?;
    Ok(CompletionData {
        search_path: search_path.unwrap_or_default(),
        objects: by_object(&columns)?,
        relations: foreign_keys
            .iter()
            .map(foreign_key)
            .collect::<Result<_, _>>()?,
        functions: functions.iter().map(signature).collect::<Result<_, _>>()?,
        own_functions: own_functions
            .iter()
            .map(|row| Ok(named(ObjectKind::Function, row)?.object))
            .collect::<Result<_, CatalogError>>()?,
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
                sampled_documents: None,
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
