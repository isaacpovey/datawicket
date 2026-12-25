use std::{path::PathBuf, time::Duration};

use datawicket_core::connection::{HostPort, Route};
use tempfile::TempDir;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpSocket},
    time::timeout,
};

use crate::{AwsTools, OpenTunnel, Tunnel, TunnelError, TunnelSettings, Tunnels};

const SOON: Duration = Duration::from_secs(10);

async fn open(port: u16) -> Result<Option<Tunnel>, TunnelError> {
    let home = TempDir::new().unwrap();
    let tunnels = Tunnels::new(TunnelSettings {
        home: home.path().to_owned(),
        local_user: "nobody".to_owned(),
        ssh_agent: None,
        aws_tools: AwsTools {
            aws: PathBuf::new(),
            session_manager_plugin: PathBuf::new(),
        },
    });
    let request = OpenTunnel {
        route: Route::Ssh {
            host: "127.0.0.1".to_owned(),
            port,
            user: String::new(),
            key: None,
        },
        target: HostPort {
            host: "db.shop.example".to_owned(),
            port: 5432,
        },
    };
    tunnels.open(request).await
}

#[tokio::test]
async fn cancelling_hangs_up_on_a_server_that_stalls() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let opening = tokio::spawn(open(listener.local_addr().unwrap().port()));
    let greeted = async {
        let (mut server, _) = listener.accept().await.unwrap();
        server.write_all(b"SSH-2.0-stalls\r\n").await.unwrap();
        let mut greeting_and_key_exchange = [0; 512];
        server
            .read_exact(&mut greeting_and_key_exchange)
            .await
            .unwrap();
        server
    };
    let mut server = timeout(SOON, greeted).await.unwrap();

    opening.abort();

    let mut rest = Vec::new();
    let hung_up = server.read_to_end(&mut rest);
    timeout(SOON, hung_up).await.unwrap().unwrap();
}

#[tokio::test(start_paused = true)]
async fn gives_up_on_a_server_that_says_nothing() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();

    let failed = open(listener.local_addr().unwrap().port()).await;

    assert!(matches!(failed, Err(TunnelError::TimedOut(_))));
}

#[tokio::test]
async fn reports_a_host_that_cannot_be_reached() {
    // Bound but not listening, so that no other test can get the port.
    let socket = TcpSocket::new_v4().unwrap();
    socket.bind("127.0.0.1:0".parse().unwrap()).unwrap();

    let failed = open(socket.local_addr().unwrap().port()).await;

    assert!(matches!(failed, Err(TunnelError::Unreachable { .. })));
}
