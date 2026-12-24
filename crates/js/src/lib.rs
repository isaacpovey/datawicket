//! Runs JavaScript in QuickJS, in a program of its own. The host supplies the objects a script
//! can reach, and they stay in the app.

mod calls;
mod child;
mod conversation;
mod error;
mod host;
#[cfg(test)]
mod hostile;
mod lexing;
mod limits;
mod objects;
mod position;
mod program;
mod run;
mod scan;
mod show;
mod unfit;
mod wire;

pub use calls::{FoundCall, find_calls};
#[doc(hidden)]
pub use child::serve_script;
pub use error::{ScriptError, StartError};
pub use host::{
    Global, HostCall, HostClass, HostError, HostObject, ITERATION_METHODS, Method, Reply,
};
pub use limits::SOURCE_LIMIT_BYTES;
pub use position::Position;
pub use run::{ScriptEvent, ScriptRequest, run};
pub use scan::{ScanOutcome, static_scan};
