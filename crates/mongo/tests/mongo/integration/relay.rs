use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use datawicket_core::connection::HostPort;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt, Result},
    net::{
        TcpListener, TcpStream,
        tcp::{OwnedReadHalf, OwnedWriteHalf},
    },
};

use crate::support::host;

/// What becomes of a message to the server that holds [`Trouble::word`].
#[derive(Clone, Copy)]
pub enum Fate {
    /// The server never gets it, and the connection stays open without a word.
    Swallowed,
    /// The server does what it says, but its answer never arrives.
    AnswerLost,
}

#[derive(Clone, Copy)]
pub struct Trouble {
    pub word: &'static str,
    pub fate: Fate,
}

/// Stands before a server and passes everything else on.
pub async fn relay((server, trouble): (HostPort, Trouble)) -> HostPort {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((client, _)) = listener.accept().await {
            let server = TcpStream::connect((server.host.as_str(), server.port));
            tokio::spawn(carry((client, server.await.unwrap()), trouble));
        }
    });
    host("127.0.0.1", port)
}

async fn carry((client, server): (TcpStream, TcpStream), trouble: Trouble) -> Result<()> {
    let (mut from_client, to_client) = client.into_split();
    let (from_server, mut to_server) = server.into_split();
    let hangs_up = Arc::new(AtomicBool::new(false));
    tokio::spawn(answers((from_server, to_client), Arc::clone(&hangs_up)));
    loop {
        let length = from_client.read_i32_le().await?;
        let mut message = vec![0; usize::try_from(length).unwrap() - 4];
        from_client.read_exact(&mut message).await?;
        let word = trouble.word.as_bytes();
        if message.windows(word.len()).any(|part| part == word) {
            match trouble.fate {
                Fate::Swallowed => continue,
                Fate::AnswerLost => hangs_up.store(true, Ordering::SeqCst),
            }
        }
        to_server.write_i32_le(length).await?;
        to_server.write_all(&message).await?;
    }
}

async fn answers(
    (mut server, mut client): (OwnedReadHalf, OwnedWriteHalf),
    hangs_up: Arc<AtomicBool>,
) -> Result<()> {
    let mut buffer = vec![0; 64 * 1024];
    loop {
        let length = server.read(&mut buffer).await?;
        if length == 0 || hangs_up.load(Ordering::SeqCst) {
            return Ok(());
        }
        client.write_all(&buffer[..length]).await?;
    }
}
