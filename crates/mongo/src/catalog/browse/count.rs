use datawicket_core::{browse::CountRequest, engine::Gate, operation::Operation};
use mongodb::bson::doc;

use super::{
    filter,
    page::{reading_label, shell_text},
};
use crate::{
    catalog::{
        Catalog,
        error::CatalogError,
        namespace::Namespace,
        read::{Command, Reader},
        view::javascript,
    },
    script::{Label, count},
};

const COUNT: &str = "count";

pub(crate) struct Counting<'a> {
    pub request: &'a CountRequest,
    pub gate: &'a dyn Gate,
}

impl Catalog {
    pub(crate) async fn count(
        &self,
        reader: Reader<'_>,
        Counting { request, gate }: Counting<'_>,
    ) -> Result<u64, CatalogError> {
        let namespace = Namespace::of(&request.object)?;
        let filter = request.filter.as_deref().map(filter::parse).transpose()?;
        let filter = filter.unwrap_or_default();
        let kind = namespace.kind(reader).await?;
        let in_view = javascript(reader, &namespace, kind).await?;
        let collection = namespace.in_shell(&self.default_database);
        let Label { risk, traits, .. } = reading_label(&filter, in_view)?;
        let operation = Operation {
            summary: format!("countDocuments {}", namespace.collection),
            source: format!("{collection}.countDocuments({})", shell_text(&filter)?),
            risk,
            objects: vec![request.object.clone()],
            traits,
        };
        gate.admit(&operation).await?;
        let document = doc! {
            "aggregate": &namespace.collection,
            "pipeline": [{ "$match": filter }, { "$count": COUNT }],
            "cursor": {},
        };
        let database = &namespace.database;
        let counted = reader.all(Command { database, document }).await?;
        // Nothing comes back when nothing matches
        Ok(counted.first().map_or(0, |counted| count(counted, COUNT)))
    }
}
