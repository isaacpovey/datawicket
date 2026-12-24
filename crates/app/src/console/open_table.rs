use std::num::NonZeroU32;

use datawicket_core::{browse::BrowseRequest, catalog::ObjectRef, connection::ConnectionId};
use datawicket_runtime::ConnectionError;
use gpui::{Context, EventEmitter};

use super::{Console, problem::Problem, run_error::RunError, runner::session_key};

const ROWS: NonZeroU32 = NonZeroU32::new(200).unwrap();

/// Asks for a tab with this text, which nobody has run yet.
pub struct OpenQuery {
    pub connection: ConnectionId,
    pub text: String,
}

impl EventEmitter<OpenQuery> for Console {}

impl Console {
    pub(super) fn open_table(&self, object: ObjectRef, cx: &Context<Self>) {
        let Some(link) = &self.link else {
            return;
        };
        let connection = link.connection.id;
        let names = link.names.clone();
        let key = session_key(&link.connection);
        let connections = self.services.connections.clone();
        let source = self.services.bridge.run(async move {
            let request = BrowseRequest {
                object,
                filter: None,
                sort: None,
                after: None,
                limit: ROWS,
            };
            let source = connections.open(key).await?.browse_source(&request)?;
            Ok::<_, ConnectionError>(source)
        });
        cx.spawn(async move |console, cx| {
            let source = source.await;
            let opened = console.update(cx, |console, cx| {
                let error = match source {
                    _ if console.link.as_ref().is_none_or(|link| link.names != names) => return,
                    Ok(Ok(text)) => return cx.emit(OpenQuery { connection, text }),
                    Ok(Err(error)) => RunError::Connection(error),
                    Err(_) => RunError::NoAnswer,
                };
                console.problem = Some(Problem::of_run(&error));
                cx.notify();
            });
            // The tab was closed.
            opened.unwrap_or(());
        })
        .detach();
    }
}
