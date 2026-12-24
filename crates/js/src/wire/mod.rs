//! What the app and the program that runs a script say to each other, as length-prefixed
//! binary messages. The app must expect anything from the other side: a script may have found
//! a bug in QuickJS and taken over its program.

mod codec;
mod message;
pub(crate) mod value;

pub(crate) use codec::{Broken, Message, Room, decode, frame};
pub(crate) use message::{
    Asked, Failure, FromChild, Handle, Question, Sandbox, SentGlobal, SentObject, SentReply,
    ToChild,
};

use codec::{Decoder, Encoder};

/// Both sides are built together, so lengths have the same size in both.
pub(crate) const LENGTH_BYTES: usize = size_of::<usize>();
