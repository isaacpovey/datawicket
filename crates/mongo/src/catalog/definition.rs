use datawicket_core::catalog::ObjectRef;
use mongodb::bson::{RawArray, RawDocument};

use super::{
    Catalog,
    error::CatalogError,
    namespace::{CollectionKind, Namespace, ShellDatabase},
    read::Reader,
};
use crate::value::{quoted, to_shell_text, to_value};

impl Catalog {
    pub(crate) async fn definition(
        &self,
        reader: Reader<'_>,
        object: &ObjectRef,
    ) -> Result<Option<String>, CatalogError> {
        let namespace = Namespace::of(object)?;
        match namespace.kind(reader).await? {
            CollectionKind::Collection | CollectionKind::TimeSeries => return Ok(None),
            CollectionKind::View => {}
        }
        let listed = namespace.options(reader).await?;
        let options = listed
            .get_document("options")
            .or(Err(CatalogError::Malformed))?;
        let database = ShellDatabase {
            name: &namespace.database,
            default: &self.default_database,
        };
        view(options, &namespace.collection)
            .map(|arguments| Some(format!("{database}.createView({arguments})")))
    }
}

fn view(options: &RawDocument, name: &str) -> Result<String, CatalogError> {
    let source = options.get_str("viewOn").or(Err(CatalogError::Malformed))?;
    let pipeline = options
        .get_array("pipeline")
        .or(Err(CatalogError::Malformed))?;
    let collation = match options.get_document("collation") {
        Ok(collation) => format!(
            ", {{ collation: {} }}",
            to_shell_text(&to_value(collation.into())?)?
        ),
        Err(_) => String::new(),
    };
    Ok(format!(
        "{}, {}, [{}]{collation}",
        quoted(name),
        quoted(source),
        stages(pipeline)?
    ))
}

fn stages(pipeline: &RawArray) -> Result<String, CatalogError> {
    let stages = pipeline
        .into_iter()
        .map(|stage| {
            let stage = to_value(stage.or(Err(CatalogError::Malformed))?)?;
            Ok(format!("\n  {},", to_shell_text(&stage)?))
        })
        .collect::<Result<String, CatalogError>>()?;
    Ok(match stages.is_empty() {
        true => stages,
        false => stages + "\n",
    })
}
