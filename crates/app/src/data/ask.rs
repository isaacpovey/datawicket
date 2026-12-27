use std::{num::NonZeroU32, sync::Arc};

use datawicket_core::{
    browse::{BrowseRequest, Condition, CountRequest, FilterRequest, PageContent, PageKey, Sort},
    catalog::{ObjectDetail, ObjectRef},
    connection::Connection,
    edit::RowEdit,
    engine::{Column, EditRequest, EngineError, Session},
    value::Value,
};
use datawicket_runtime::{ConnectionError, Connections};
use datawicket_store::Connections as ConnectionStore;

use super::paging::Next;
use crate::{
    console::{Access, is_same_place},
    read_route::ReadRoute,
    services::Services,
    sidebar::person,
};

/// As many rows as one question brings.
pub const PAGE_ROWS: NonZeroU32 = NonZeroU32::new(200).unwrap();

#[derive(Debug, Clone, thiserror::Error)]
pub enum AskError {
    #[error(transparent)]
    Connection(#[from] ConnectionError),
    /// What is on screen came from another server or environment.
    #[error("the connection was changed")]
    Moved,
    #[error("the work stopped without an answer")]
    NoAnswer,
}

impl From<EngineError> for AskError {
    fn from(error: EngineError) -> Self {
        Self::Connection(error.into())
    }
}

/// Which rows are asked for, and in which order.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Question {
    pub filter: Option<String>,
    pub sort: Option<Sort>,
}

/// A table or collection as a person sees it, and how to reach it.
#[derive(Clone)]
pub struct Place {
    connections: Connections,
    saved: ConnectionStore,
    connection: Connection,
    pub object: ObjectRef,
    reads: ReadRoute,
}

pub struct Asked {
    pub question: Question,
    pub after: Option<PageKey>,
    pub rows: NonZeroU32,
    /// The size of the rows that stay.
    pub held: usize,
}

/// Rows ready to show.
pub struct Fetched {
    /// `None` for documents.
    pub columns: Option<Vec<Column>>,
    pub rows: Vec<Vec<Value>>,
    pub next: Next,
    pub held: usize,
    pub order_at_first: Option<Sort>,
}

type Answer<T> = Result<T, AskError>;

impl Place {
    pub fn new(
        services: &Services,
        (connection, object, reads): (&Connection, &ObjectRef, ReadRoute),
    ) -> Self {
        Self {
            connections: services.connections.clone(),
            saved: services.saved.store.clone(),
            connection: connection.clone(),
            object: object.clone(),
            reads,
        }
    }

    pub fn of_other(&self, object: &ObjectRef) -> Self {
        Self {
            object: object.clone(),
            ..self.clone()
        }
    }

    /// `Connections` follows changed settings to wherever they lead, but what is on screen does
    /// not.
    async fn session(&self) -> Answer<Arc<dyn Session>> {
        let id = self.connection.id;
        let session = self.reads.open(&self.connections, person(id)).await?;
        let saved = self.saved.load(id).await.map_err(ConnectionError::from)?;
        // After opening, so that no change can come in between.
        match is_same_place(&self.connection, &saved) {
            true => Ok(session),
            false => Err(AskError::Moved),
        }
    }

    fn request(&self, question: Question) -> BrowseRequest {
        BrowseRequest {
            object: self.object.clone(),
            filter: question.filter,
            sort: question.sort,
            after: None,
            limit: PAGE_ROWS,
        }
    }

    pub async fn page(self, asked: Asked) -> Answer<Fetched> {
        let request = BrowseRequest {
            after: asked.after,
            limit: asked.rows,
            ..self.request(asked.question)
        };
        let page = self.session().await?.browse(&request).await?;
        let (columns, rows) = match page.content {
            PageContent::Rows { columns, rows } => (Some(columns), rows),
            PageContent::Documents(documents) => {
                (None, documents.into_iter().map(|it| vec![it]).collect())
            }
        };
        let size: usize = rows.iter().flatten().map(Value::size).sum();
        let held = asked.held + size;
        Ok(Fetched {
            columns,
            next: Next::of((page.next, held)),
            rows,
            held,
            order_at_first: page.order_at_first,
        })
    }

    pub async fn detail(self) -> Answer<ObjectDetail> {
        Ok(self.session().await?.describe(&self.object).await?)
    }

    pub async fn count(self, filter: Option<String>) -> Answer<u64> {
        let request = CountRequest {
            object: self.object.clone(),
            filter,
        };
        Ok(self.session().await?.count(&request).await?)
    }

    pub async fn source(self, question: Question) -> Answer<String> {
        let request = self.request(question);
        Ok(self.session().await?.browse_source(&request)?)
    }

    pub async fn filter(self, request: FilterRequest) -> Answer<String> {
        Ok(self.session().await?.filter_source(&request)?)
    }

    /// How many rows meet all of these.
    pub async fn count_where(self, conditions: Vec<Condition>) -> Answer<u64> {
        let request = FilterRequest {
            within: None,
            conditions,
        };
        let filter = self.session().await?.filter_source(&request)?;
        self.count(Some(filter)).await
    }

    /// As it is now, or nothing when it is gone.
    pub async fn row_where(self, conditions: Vec<Condition>) -> Answer<Fetched> {
        let request = FilterRequest {
            within: None,
            conditions,
        };
        let filter = self.session().await?.filter_source(&request)?;
        let asked = Asked {
            question: Question {
                filter: Some(filter),
                sort: None,
            },
            after: None,
            rows: NonZeroU32::MIN,
            held: 0,
        };
        self.page(asked).await
    }

    /// The statements that would save these.
    pub async fn plan(self, edits: Arc<[RowEdit]>) -> Answer<Vec<String>> {
        let planned = self.session().await?.plan_edits(&edits)?;
        Ok(planned.into_iter().map(|it| it.source).collect())
    }

    pub async fn save(self, edits: Arc<[RowEdit]>, access: Access) -> Answer<()> {
        let request = EditRequest {
            edits: edits.to_vec(),
            gate: access.gate(),
        };
        Ok(self.session().await?.apply_edits(request).await?)
    }
}
