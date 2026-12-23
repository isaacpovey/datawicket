use std::{
    fmt, io,
    pin::Pin,
    sync::Arc,
    task::{Context, Poll},
};

use tokio::{
    io::{AsyncRead, AsyncWrite, ReadBuf, unix::AsyncFd},
    net::UnixStream,
    sync::OwnedSemaphorePermit,
};

use crate::platform::macos::ProcessWatch;

/// Bytes to and from one identified agent. It ends when the agent exits or runs another
/// program, even if something else still holds the other end open.
pub struct AgentStream {
    socket: UnixStream,
    agent: Arc<AsyncFd<ProcessWatch>>,
    /// Wakes a blocked writer. `AsyncFd::poll_read_ready` remembers one waker only, and that
    /// one belongs to the reader.
    writer_wakes: Pin<Box<dyn Future<Output = ()> + Send>>,
    _slot: OwnedSemaphorePermit,
}

pub(crate) struct StreamParts {
    pub socket: UnixStream,
    pub watch: ProcessWatch,
    pub slot: OwnedSemaphorePermit,
}

impl AgentStream {
    pub(crate) fn new(parts: StreamParts) -> io::Result<Self> {
        let agent = Arc::new(parts.watch.into_async()?);
        let watched = Arc::clone(&agent);
        Ok(Self {
            socket: parts.socket,
            agent,
            // An error means the runtime is shutting down, which ends the connection too.
            writer_wakes: Box::pin(async move { drop(watched.readable().await) }),
            _slot: parts.slot,
        })
    }
}

impl fmt::Debug for AgentStream {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("AgentStream")
            .field("socket", &self.socket)
            .finish_non_exhaustive()
    }
}

impl AsyncRead for AgentStream {
    fn poll_read(
        self: Pin<&mut Self>,
        context: &mut Context<'_>,
        buffer: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        if this.agent.poll_read_ready(context).is_ready() {
            return Poll::Ready(Ok(()));
        }
        Pin::new(&mut this.socket).poll_read(context, buffer)
    }
}

impl AsyncWrite for AgentStream {
    fn poll_write(
        self: Pin<&mut Self>,
        context: &mut Context<'_>,
        bytes: &[u8],
    ) -> Poll<io::Result<usize>> {
        let this = self.get_mut();
        // Asked first because `writer_wakes` must not be polled again once it has finished.
        if this.agent.get_ref().has_ended() {
            return Poll::Ready(Err(io::ErrorKind::BrokenPipe.into()));
        }
        match Pin::new(&mut this.socket).poll_write(context, bytes) {
            Poll::Pending => this
                .writer_wakes
                .as_mut()
                .poll(context)
                .map(|()| Err(io::ErrorKind::BrokenPipe.into())),
            written @ Poll::Ready(_) => written,
        }
    }

    fn poll_flush(self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.get_mut().socket).poll_flush(context)
    }

    fn poll_shutdown(self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.get_mut().socket).poll_shutdown(context)
    }
}
