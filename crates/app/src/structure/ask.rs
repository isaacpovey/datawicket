use datawicket_core::{
    catalog::{ObjectKind, ObjectRef},
    connection::ConnectionId,
};
use datawicket_runtime::{ConnectionError, Connections};

use super::content::{Answer, Content};
use crate::sidebar::person;

/// An object, and how to reach it. Every question opens its connection if needed.
#[derive(Clone)]
pub struct Asked {
    pub connections: Connections,
    pub connection: ConnectionId,
    pub object: ObjectRef,
}

impl Asked {
    /// A collection is sampled again each time.
    pub async fn content(self) -> Result<Content, ConnectionError> {
        let session = self.connections.open(person(self.connection)).await?;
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

    pub async fn source(self) -> Result<Option<String>, ConnectionError> {
        let session = self.connections.open(person(self.connection)).await?;
        Ok(session.definition(&self.object).await?)
    }
}
