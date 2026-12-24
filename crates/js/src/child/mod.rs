//! The program that runs one script. It reaches nothing but its socket to the app.

mod host_class;
mod intrinsics;
pub(crate) mod isolation;
mod read;
mod read_error;
mod rejections;
mod report;
mod script;
mod session;
mod statements;
mod thrown;
mod value_class;
mod write;

use std::{
    io::{self, Read, Write},
    os::{fd::AsFd, unix::net::UnixStream},
    panic,
    process::{self, ExitCode},
    thread,
};

use crate::{
    limits::{BUILD, THREAD_STACK_BYTES},
    wire::{Broken, FromChild, LENGTH_BYTES, Room, ToChild, decode, frame},
};
use isolation::{close_inherited_files, sandbox};
use script::Script;
use session::Session;

/// The whole of `datawicket-script`. Its standard output is the socket to the app. Its standard
/// input is a pipe that ends with the app, and ends the program even while the script is stuck
/// in a built-in.
pub fn serve_script() -> ExitCode {
    // A thread that panics must not leave the app waiting
    panic::set_hook(Box::new(|_| process::abort()));
    match listen() {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => ExitCode::FAILURE,
    }
}

fn listen() -> io::Result<()> {
    close_inherited_files()?;
    let mut app = UnixStream::from(io::stdout().as_fd().try_clone_to_owned()?);
    app.write_all(&frame(&FromChild::Hello {
        build: BUILD.to_owned(),
        sandbox: sandbox(),
    }))?;
    let ToChild::Start { source, globals } = next_message(&mut app)? else {
        return Err(io::ErrorKind::InvalidData.into());
    };
    thread::Builder::new()
        .stack_size(THREAD_STACK_BYTES)
        .spawn(move || Script { source, globals }.run(Session::new(app)))?;
    // The app never writes to this pipe, so this waits until the app is gone
    io::copy(&mut io::stdin(), &mut io::sink()).map(drop)
}

/// The app is not limited in what it sends. QuickJS limits what the script can hold of it.
fn next_message(app: &mut UnixStream) -> io::Result<ToChild> {
    let mut length = [0; LENGTH_BYTES];
    app.read_exact(&mut length)?;
    let mut content = vec![0; usize::from_le_bytes(length)];
    app.read_exact(&mut content)?;
    let room = Room {
        bytes: usize::MAX,
        levels: usize::MAX,
    };
    decode(&content, room).map_err(|Broken| io::ErrorKind::InvalidData.into())
}
