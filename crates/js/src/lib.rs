//! Runs JavaScript in QuickJS. The host supplies the objects a script can reach.

mod capture;
mod error;
mod host;
mod host_class;
mod intrinsics;
mod lexing;
mod limits;
mod read;
mod rejections;
mod run;
mod scan;
mod script;
mod session;
mod show;
mod source_map;
mod statements;
mod thrown;
mod unfit;
mod value_class;
mod write;

pub use error::{Position, ScriptError};
pub use host::{Global, HostCall, HostClass, HostError, HostObject, Method, Reply};
pub use limits::{MEMORY_LIMIT_BYTES, OUTPUT_LIMIT_BYTES, SOURCE_LIMIT_BYTES};
pub use run::{ScriptEvent, ScriptRequest, run};
pub use scan::{ScanOutcome, static_scan};
