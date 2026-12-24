//! Queries that were given a name.

mod known;
mod naming;
mod page;

pub use self::{
    known::KnownQueries,
    naming::{Reason, ask_for_name, save_query},
    page::SavedQueriesPage,
};
