//! Everything the app reads from the server without the user writing a query.

mod browse;
mod completion;
mod definition;
mod describe;
mod error;
mod list;
mod object;

use std::time::Duration;

pub(crate) use browse::{Browse, ReadsOnly, browse_source, filter_source};
pub(crate) use completion::completion_data;
pub(crate) use definition::definition;
pub(crate) use describe::describe;
pub(crate) use error::CatalogError;
pub(crate) use list::list;

/// For one call, which may send several queries.
pub(crate) const TIME_LIMIT: Duration = Duration::from_secs(30);
