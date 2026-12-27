use std::sync::Arc;

use datawicket_core::{
    catalog::{ObjectKind, ObjectRef},
    engine::Session,
};
use datawicket_runtime::{ConnectionSettings, Connections};

use super::content::{Answer, Content};
use crate::read_route::{AskError, ReadRoute};

/// An object, and how to reach it. Every question opens its connection if needed.
#[derive(Clone)]
pub struct Asked {
    pub connections: Connections,
    pub connection: ConnectionSettings,
    pub object: ObjectRef,
}

impl Asked {
    async fn session(&self) -> Result<Arc<dyn Session>, AskError> {
        ReadRoute::Automatic
            .open_at(&self.connections, &self.connection)
            .await
    }

    /// A collection is sampled again each time.
    pub async fn content(self) -> Result<Content, AskError> {
        let session = self.session().await?;
        let object = &self.object;
        let answer = match object.kind {
            ObjectKind::Table | ObjectKind::Collection => Answer {
                detail: Some(session.describe(object).await?),
                source: None,
            },
            ObjectKind::View | ObjectKind::MaterializedView => {
                let (detail, source) =
                    tokio::try_join!(session.describe(object), session.definition(object))?;
                Answer {
                    detail: Some(detail),
                    source,
                }
            }
            ObjectKind::Database | ObjectKind::Schema | ObjectKind::Function | ObjectKind::Type => {
                Answer {
                    detail: None,
                    source: session.definition(object).await?,
                }
            }
        };
        Ok(Content::new(object.kind, answer))
    }

    pub async fn source(self) -> Result<Option<String>, AskError> {
        let session = self.session().await?;
        Ok(session.definition(&self.object).await?)
    }
}
