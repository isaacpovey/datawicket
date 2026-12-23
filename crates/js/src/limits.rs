// Adapted from dbflux crates/dbflux_js/src/limits.rs at 9494af22a552e5fe50c557373bb8c3f9d223b652.

use std::time::Duration;

/// What one script may allocate inside QuickJS, and again in values held outside it.
pub(crate) const MEMORY_LIMIT_BYTES: usize = 64 * 1024 * 1024;

/// What one script may print and return in total.
pub(crate) const OUTPUT_LIMIT_BYTES: usize = 64 * 1024 * 1024;

pub const SOURCE_LIMIT_BYTES: usize = 1024 * 1024;

/// Bounds the arguments of all host calls in progress. A getter can start a call while the
/// arguments of another are read. A small object that repeats one reference can grow far
/// past the memory limit once it is copied out.
pub(crate) const ARGUMENT_LIMIT_BYTES: usize = 64 * 1024 * 1024;

/// Copying a value of the deepest kind takes up to half of this in a debug build.
pub(crate) const STACK_LIMIT_BYTES: usize = 2 * 1024 * 1024;

/// Leaves room for Rust and host code called when the script's own stack is nearly full.
pub(crate) const THREAD_STACK_BYTES: usize = 8 * 1024 * 1024;

/// Counts scripts that were stopped but are stuck in a built-in that cannot be interrupted.
pub(crate) const LIVE_THREAD_LIMIT: usize = 32;

pub(crate) const VALUE_DEPTH_LIMIT: usize = 100;

pub(crate) const MESSAGE_LIMIT_CHARS: usize = 2_000;

pub(crate) const EVENT_BUFFER: usize = 64;

/// How long a stopped script has to end before its stream is closed without it.
pub(crate) const STOP_GRACE: Duration = Duration::from_millis(100);
