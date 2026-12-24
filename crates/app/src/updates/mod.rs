//! Says when a newer version is out. Asks GitHub at most once a day.

mod check;
mod github;
mod line;

pub use self::{
    github::{AskGitHub, ask_github, source_page},
    line::UpdateLine,
};

pub const THIS_VERSION: &str = env!("CARGO_PKG_VERSION");
