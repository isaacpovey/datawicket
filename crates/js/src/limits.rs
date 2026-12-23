// Adapted from dbflux crates/dbflux_js/src/limits.rs at 9494af22a552e5fe50c557373bb8c3f9d223b652.

use std::time::Duration;

/// What one script may allocate inside QuickJS, and again in values held outside it.
pub const MEMORY_LIMIT_BYTES: usize = 64 * 1024 * 1024;

/// What one script may print and return in total.
pub const OUTPUT_LIMIT_BYTES: usize = 64 * 1024 * 1024;

pub const SOURCE_LIMIT_BYTES: usize = 1024 * 1024;

/// Bounds the arguments of one host call. A small object that repeats one reference
/// can grow far past the memory limit once it is copied out.
pub(crate) const ARGUMENT_LIMIT_BYTES: usize = 64 * 1024 * 1024;

pub(crate) const STACK_LIMIT_BYTES: usize = 512 * 1024;

/// Leaves room for Rust and host code called when the script's own stack is nearly full.
pub(crate) const THREAD_STACK_BYTES: usize = 8 * 1024 * 1024;

pub(crate) const VALUE_DEPTH_LIMIT: usize = 100;

pub(crate) const MESSAGE_LIMIT_CHARS: usize = 2_000;

pub(crate) const EVENT_BUFFER: usize = 64;

/// How long a stopped script has to end before its stream is closed without it.
pub(crate) const STOP_GRACE: Duration = Duration::from_millis(100);
