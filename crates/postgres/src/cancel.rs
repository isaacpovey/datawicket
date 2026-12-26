use std::{
    io,
    net::SocketAddr,
    pin::Pin,
    task::{Context, Poll},
    time::Duration,
};

use tokio::{
    io::{AsyncRead, AsyncWrite, ReadBuf, copy, sink},
    net::TcpStream,
    time::timeout,
};
use tokio_postgres::{CancelToken, tls::MakeTlsConnect};
use tokio_postgres_rustls::MakeRustlsConnect;

use crate::{connection::CONNECT_TIMEOUT, error::PostgresError};

/// For a server that takes a request to cancel and does not hang up.
const HANG_UP_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Clone)]
pub(crate) struct Canceller {
    pub token: CancelToken,
    pub tls: MakeRustlsConnect,
    /// The real name, because that is what TLS checks.
    pub host: String,
    pub server: SocketAddr,
}

/// The tunnel program of AWS hangs up as soon as this side has nothing more to send, which says
/// nothing about the server. So the server has to be first.
struct NeverSaysItIsDone(TcpStream);

impl Canceller {
    /// The server hangs up once it has told the statement to stop. Before that, the cancel could
    /// still hit the next one.
    pub(crate) async fn cancel(&self) -> Result<(), PostgresError> {
        let Ok(Ok(mut socket)) = timeout(CONNECT_TIMEOUT, self.send()).await else {
            return Err(PostgresError::Unresponsive);
        };
        // However this ends, the request was sent.
        drop(timeout(HANG_UP_TIMEOUT, copy(&mut socket, &mut sink())).await);
        Ok(())
    }

    /// The driver drops the socket it gets, so this gives back a second handle.
    pub(crate) async fn send(&self) -> io::Result<TcpStream> {
        let socket = TcpStream::connect(self.server).await?.into_std()?;
        socket.set_nodelay(true)?;
        let second = TcpStream::from_std(socket.try_clone()?)?;
        let socket = NeverSaysItIsDone(TcpStream::from_std(socket)?);
        let Ok(tls) = MakeTlsConnect::<NeverSaysItIsDone>::make_tls_connect(
            &mut self.tls.clone(),
            &self.host,
        );
        let asked = self.token.cancel_query_raw(socket, tls).await;
        asked.map_err(io::Error::other)?;
        Ok(second)
    }
}

impl AsyncRead for NeverSaysItIsDone {
    fn poll_read(
        self: Pin<&mut Self>,
        context: &mut Context<'_>,
        buffer: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.get_mut().0).poll_read(context, buffer)
    }
}

impl AsyncWrite for NeverSaysItIsDone {
    fn poll_write(
        self: Pin<&mut Self>,
        context: &mut Context<'_>,
        bytes: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.get_mut().0).poll_write(context, bytes)
    }

    fn poll_flush(self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.get_mut().0).poll_flush(context)
    }

    fn poll_shutdown(self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.poll_flush(context)
    }
}
