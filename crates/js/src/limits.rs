// Adapted from dbflux crates/dbflux_js/src/limits.rs at 9494af22a552e5fe50c557373bb8c3f9d223b652.

use std::time::Duration;

/// What one script may allocate inside QuickJS, and again in values held outside it.
pub(crate) const MEMORY_LIMIT_BYTES: usize = 64 * 1024 * 1024;

/// What one script may print and return in total.
pub(crate) const OUTPUT_LIMIT_BYTES: usize = 64 * 1024 * 1024;

pub const SOURCE_LIMIT_BYTES: usize = 1024 * 1024;

/// Bounds the arguments of all host calls in progress. A getter can start a call while the
/// arguments of another are read. A small object that repeats one reference can grow far
/// past the memory limit once it is copied out. Also bounds what one message can take in the
/// app once it is decoded.
pub(crate) const ARGUMENT_LIMIT_BYTES: usize = 64 * 1024 * 1024;

/// What one message to the app may take on its way. A value is never longer than in memory,
/// and nothing else in a message comes near the rest.
pub(crate) const MESSAGE_LIMIT_BYTES: usize = ARGUMENT_LIMIT_BYTES + 1024;

/// How long the rest of a message may take once it has begun.
pub(crate) const LONGEST_MESSAGE: Duration = Duration::from_secs(5);

/// macOS takes about 0.3 seconds to check a program it has not seen before.
pub(crate) const LONGEST_START: Duration = Duration::from_secs(10);

/// More than a script can hold in its memory limit.
pub(crate) const LIVE_OBJECT_LIMIT: usize = 100_000;

/// Differs between an app and a script program that were built from different sources of this
/// crate, so also when they would not understand each other.
pub(crate) const BUILD: &str = env!("SCRIPT_BUILD");

/// Copying a value of the deepest kind takes up to half of this in a debug build.
pub(crate) const STACK_LIMIT_BYTES: usize = 2 * 1024 * 1024;

/// Leaves room for Rust and host code called when the script's own stack is nearly full.
pub(crate) const THREAD_STACK_BYTES: usize = 8 * 1024 * 1024;

/// Each is a process, and counts until that is gone.
pub(crate) const LIVE_SCRIPT_LIMIT: usize = 32;

pub(crate) const VALUE_DEPTH_LIMIT: usize = 100;

pub(crate) const MESSAGE_LIMIT_CHARS: usize = 2_000;

/// One place is kept for the last event.
pub(crate) const EVENT_BUFFER: usize = 64;

/// How long the last event waits for a killed program and a host call to be gone.
pub(crate) const KILL_GRACE: Duration = Duration::from_millis(100);

/// How long the app goes on reading after a program ended by itself.
pub(crate) const EXIT_GRACE: Duration = Duration::from_secs(1);
