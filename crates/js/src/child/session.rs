use std::{
    cell::{Cell, RefCell},
    io::{self, BufWriter, Write},
    ops::Range,
    os::unix::net::UnixStream,
    process, thread,
};

use datawicket_core::value::Value;

use super::next_message;
use crate::{
    host::HostClass,
    limits::{ARGUMENT_LIMIT_BYTES, MEMORY_LIMIT_BYTES},
    wire::{Failure, FromChild, Handle, Question, SentObject, SentReply, ToChild, frame},
};

/// The script's link to the app, and what it holds outside QuickJS.
pub(crate) struct Session {
    app: RefCell<BufWriter<UnixStream>>,
    classes: RefCell<Vec<&'static HostClass>>,
    arguments_left: Cell<usize>,
    held: Cell<usize>,
}

impl Session {
    pub fn new(app: UnixStream) -> Self {
        Self {
            app: RefCell::new(BufWriter::new(app)),
            classes: RefCell::default(),
            arguments_left: Cell::new(ARGUMENT_LIMIT_BYTES),
            held: Cell::new(0),
        }
    }

    /// Nothing of the script runs after this. The app kills the program once it has read it.
    pub fn finish(&self, outcome: Result<(), Failure>) -> ! {
        self.send(&FromChild::Finished(outcome));
        loop {
            thread::park();
        }
    }

    pub fn print(&self, text: String) {
        self.send(&FromChild::Print(text));
    }

    pub fn show(&self, label: Range<usize>, value: Value) {
        self.send(&FromChild::Result { label, value });
    }

    pub fn show_object(&self, label: Range<usize>, object: Handle) -> Result<SentReply, String> {
        self.ask(&FromChild::HostResult { label, object })
    }

    pub fn call(&self, object: Handle, question: Question) -> Result<SentReply, String> {
        self.ask(&FromChild::Call { object, question })
    }

    /// Told along with whatever is said next.
    pub fn release_object(&self, object: Handle) {
        self.write(&FromChild::Release(object))
            .unwrap_or_else(|_gone| process::exit(1));
    }

    pub fn class_of(&self, object: &SentObject) -> Option<&'static HostClass> {
        let mut classes = self.classes.borrow_mut();
        classes.extend(object.definition);
        classes.get(object.class).copied()
    }

    /// Counts memory a script keeps in use outside QuickJS, which QuickJS's own limit misses.
    pub fn hold(&self, bytes: usize) {
        let held = self.held.get() + bytes;
        if held > MEMORY_LIMIT_BYTES {
            self.finish(Err(Failure::OutOfMemory));
        }
        self.held.set(held);
    }

    pub fn release(&self, bytes: usize) {
        self.held.set(self.held.get() - bytes);
    }

    /// Runs `call`, and gives back what it took of the argument limit once it is over.
    pub fn with_arguments<T>(&self, call: impl FnOnce() -> T) -> T {
        let before = self.arguments_left.get();
        let result = call();
        self.arguments_left.set(before);
        result
    }

    /// `None` when there is not enough left.
    pub fn take_arguments(&self, bytes: usize) -> Option<()> {
        let left = self.arguments_left.get().checked_sub(bytes)?;
        self.arguments_left.set(left);
        Some(())
    }

    fn ask(&self, question: &FromChild) -> Result<SentReply, String> {
        self.send(question);
        match next_message(self.app.borrow_mut().get_mut()) {
            Ok(ToChild::Answer(answer)) => answer,
            Ok(ToChild::Start { .. }) | Err(_) => process::exit(1),
        }
    }

    /// Without the app there is nothing left to do.
    fn send(&self, message: &FromChild) {
        self.write(message)
            .and_then(|()| self.app.borrow_mut().flush())
            .unwrap_or_else(|_gone| process::exit(1));
    }

    fn write(&self, message: &FromChild) -> io::Result<()> {
        self.app.borrow_mut().write_all(&frame(message))
    }
}
