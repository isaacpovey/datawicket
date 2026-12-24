//! Watches what an agent sends before anything reads it. Every message is one line.

use std::{
    io,
    pin::Pin,
    task::{Context, Poll, ready},
    time::Duration,
};

use tokio::{
    io::{AsyncRead, ReadBuf},
    time::{Sleep, sleep},
};

use super::quotes::Quotes;

/// For every message that has begun. Between two of them, an agent may be silent for as long as it
/// likes.
pub(super) const WHOLE_MESSAGE_WITHIN: Duration = Duration::from_mins(1);
/// The longest query is 1 MiB, and JSON can need six bytes for one of them.
const LONGEST_MESSAGE: usize = 6 * 1024 * 1024 + 64 * 1024;
/// Lists, objects and commas. In memory, a part can take a hundred times what it takes here.
const MOST_PARTS: usize = 1000;

/// Fails for good at the first message that is too long, too slow or has too much in it.
pub(super) struct Incoming<R> {
    read: R,
    line: Line,
    /// `None` between two messages.
    ends: Option<Pin<Box<Sleep>>>,
}

/// What came of a message so far.
#[derive(Default)]
struct Line {
    length: usize,
    parts: usize,
    quotes: Quotes,
}

impl<R> Incoming<R> {
    pub(super) fn from(read: R) -> Self {
        Self {
            read,
            line: Line::default(),
            ends: None,
        }
    }

    fn hears(&mut self, new: &[u8]) -> io::Result<()> {
        for byte in new {
            self.line.takes(*byte)?;
        }
        if self.line.length == 0 {
            self.ends = None;
        } else if self.ends.is_none() || new.contains(&b'\n') {
            self.ends = Some(Box::pin(sleep(WHOLE_MESSAGE_WITHIN)));
        }
        Ok(())
    }
}

impl Line {
    fn takes(&mut self, byte: u8) -> io::Result<()> {
        if byte == b'\n' {
            *self = Self::default();
            return Ok(());
        }
        self.length += 1;
        let is_outside = self.quotes.are_closed_before(byte.into());
        self.parts += usize::from(is_outside && matches!(byte, b'{' | b'[' | b','));
        match self.length > LONGEST_MESSAGE || self.parts > MOST_PARTS {
            true => Err(io::ErrorKind::InvalidData.into()),
            false => Ok(()),
        }
    }
}

impl<R: AsyncRead + Unpin> AsyncRead for Incoming<R> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
        buffer: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        // First, because one byte now and then would put it off for ever.
        if let Some(ends) = &mut self.ends
            && ends.as_mut().poll(context).is_ready()
        {
            return Poll::Ready(Err(io::ErrorKind::TimedOut.into()));
        }
        let before = buffer.filled().len();
        ready!(Pin::new(&mut self.read).poll_read(context, buffer))?;
        Poll::Ready(self.hears(&buffer.filled()[before..]))
    }
}
