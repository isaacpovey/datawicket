use std::{sync::Arc, time::Duration};

use datawicket_core::connection::HostPort;
use tokio::{
    io::copy_bidirectional,
    net::{TcpListener, TcpStream},
    task::JoinSet,
    time::timeout,
};
use tokio_util::sync::CancellationToken;

use super::{MAX_CONNECTIONS, Session, open_channel};

const OPEN_LIMIT: Duration = Duration::from_secs(15);

pub struct Forward {
    pub listener: TcpListener,
    pub session: Arc<Session>,
    pub target: HostPort,
    pub ended: CancellationToken,
}

impl Forward {
    pub async fn run(self) {
        let _ended = self.ended.clone().drop_guard();
        let mut connections = JoinSet::new();
        loop {
            tokio::select! {
                () = self.ended.cancelled() => return,
                Some(_) = connections.join_next() => {}
                accepted = self.listener.accept(), if connections.len() < MAX_CONNECTIONS => {
                    let Ok((local, _)) = accepted else { return };
                    connections.spawn(relay(local, Arc::clone(&self.session), self.target.clone()));
                }
            }
        }
    }
}

/// Buffers are bounded: a fixed one each way here, and the SSH window, which
/// russh only reopens as the local side reads.
async fn relay(mut local: TcpStream, session: Arc<Session>, target: HostPort) {
    // Whatever goes wrong, the program on the local side sees its connection close.
    if local.set_nodelay(true).is_ok()
        && let Ok(Ok(channel)) = timeout(OPEN_LIMIT, open_channel(&session, &target)).await
    {
        copy_bidirectional(&mut local, &mut channel.into_stream())
            .await
            .ok();
    }
}
