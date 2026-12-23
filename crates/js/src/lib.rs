//! Runs JavaScript in QuickJS. The host supplies the objects a script can reach.

mod error;
mod host;
mod host_class;
mod host_objects;
mod intrinsics;
mod lexing;
mod limits;
mod position;
mod read;
mod rejections;
mod report;
mod run;
mod scan;
mod script;
mod session;
mod show;
mod statements;
mod thrown;
mod unfit;
mod value_class;
mod write;

pub use error::ScriptError;
pub use host::{Global, HostCall, HostClass, HostError, HostObject, Method, Reply};
pub use limits::SOURCE_LIMIT_BYTES;
pub use position::Position;
pub use run::{ScriptEvent, ScriptRequest, run};
pub use scan::{ScanOutcome, static_scan};
