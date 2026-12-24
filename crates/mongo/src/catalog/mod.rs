//! Everything the app reads from the server without the user writing a script.

mod browse;
mod completion;
mod definition;
mod describe;
mod error;
mod indexes;
mod list;
mod namespace;
mod read;
mod relations;
mod sample;
mod view;

pub(crate) use browse::{
    Browsing, Counting, Literal, ReadsOnly, bracketed, filter_source, literal, only_value,
};
pub(crate) use error::CatalogError;
pub(crate) use namespace::{Namespace, ShellDatabase, can_be_a_database};
pub(crate) use read::{Call, TIME_LIMIT};
pub use sample::EXAMPLES;
pub(crate) use sample::type_name;
pub(crate) use view::{JavaScript, javascript_in_any};

use sample::Samples;

pub(crate) struct Catalog {
    /// What `db` means in a script on this connection.
    default_database: String,
    samples: Samples,
}

impl Catalog {
    pub(crate) fn of(default_database: String) -> Self {
        Self {
            default_database,
            samples: Samples::default(),
        }
    }

    pub(crate) fn forget_samples(&self) {
        self.samples.clear();
    }
}
