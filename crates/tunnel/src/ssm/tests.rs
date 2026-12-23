use std::{
    net::Ipv4Addr,
    os::unix::fs::symlink,
    path::{Path, PathBuf},
    pin::pin,
    time::{Duration, Instant},
};

use datawicket_core::connection::{HostPort, Route};
use rustix::process::{Pid, Signal, getpgid, kill_process, test_kill_process};
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::{
    net::TcpListener,
    runtime::Runtime,
    task::JoinSet,
    time::{sleep, timeout},
};

use super::{AwsTools, says_expired};
use crate::{OpenTunnel, Tunnel, TunnelError, TunnelSettings, Tunnels};

const SOON: Duration = Duration::from_secs(10);

/// A folder with stand-ins for `aws` and `session-manager-plugin`.
struct Fakes(TempDir);

impl Fakes {
    fn new(aws: &str) -> Self {
        let folder = TempDir::new().unwrap();
        let fakes = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/ssm/fakes");
        symlink(fakes.join(aws), folder.path().join("aws")).unwrap();
        symlink(
            fakes.join("plugin.sh"),
            folder.path().join("session-manager-plugin"),
        )
        .unwrap();
        Self(folder)
    }

    fn path(&self, name: &str) -> PathBuf {
        self.0.path().join(name)
    }

    async fn open(&self) -> Result<Tunnel, TunnelError> {
        let tunnels = Tunnels::new(TunnelSettings {
            home: self.0.path().to_owned(),
            local_user: "nobody".to_owned(),
            ssh_agent: None,
            aws_tools: AwsTools {
                aws: self.path("aws"),
                session_manager_plugin: self.path("session-manager-plugin"),
            },
        });
        let request = OpenTunnel {
            route: Route::AwsSsm {
                instance: "i-0123456789abcdef0".to_owned(),
                profile: "--shop".to_owned(),
                region: "eu-west-1".to_owned(),
            },
            target: HostPort {
                host: r#"db","x":"y"#.to_owned(),
                port: 5432,
            },
        };
        Ok(tunnels.open(request).await?.unwrap())
    }

    /// Waits until the fake has written the file.
    async fn read(&self, name: &str) -> String {
        let written = async {
            loop {
                match std::fs::read_to_string(self.path(name)) {
                    Ok(text) => return text,
                    Err(_) => sleep(Duration::from_millis(10)).await,
                }
            }
        };
        timeout(SOON, written).await.unwrap()
    }

    async fn plugin(&self) -> Pid {
        Pid::from_raw(self.read("plugin").await.trim().parse().unwrap()).unwrap()
    }

    async fn parameters(&self) -> Value {
        let arguments = self.read("arguments").await;
        let parameters = arguments
            .lines()
            .find_map(|line| line.strip_prefix("--parameters="));
        serde_json::from_str(parameters.unwrap()).unwrap()
    }

    async fn port(&self) -> u16 {
        let parameters = self.parameters().await;
        let port = parameters["localPortNumber"][0].as_str();
        port.unwrap().parse().unwrap()
    }

    async fn let_the_plugin_listen(&self) {
        std::fs::write(self.path("port"), self.port().await.to_string()).unwrap();
    }

    async fn open_ready(&self) -> Tunnel {
        let (tunnel, ()) = tokio::join!(self.open(), self.let_the_plugin_listen());
        tunnel.unwrap()
    }
}

async fn assert_stops(process: Pid) {
    let started = Instant::now();
    while test_kill_process(process).is_ok() {
        assert!(started.elapsed() < SOON, "still running");
        sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn is_ready_once_the_port_accepts() {
    let fakes = Fakes::new("ready.sh");
    let mut opening = pin!(fakes.open());

    let too_early = timeout(Duration::from_secs(1), &mut opening).await;
    assert!(too_early.is_err());
    fakes.let_the_plugin_listen().await;
    let tunnel = opening.await.unwrap();

    let expected = (Ipv4Addr::LOCALHOST, fakes.port().await).into();
    assert_eq!(tunnel.local_address(), expected);
}

#[tokio::test]
async fn refuses_a_port_held_by_another_program() {
    let fakes = Fakes::new("ready.sh");
    let take_the_port = async {
        fakes.plugin().await;
        TcpListener::bind((Ipv4Addr::LOCALHOST, fakes.port().await))
            .await
            .unwrap()
    };

    let (opened, _other_program) = tokio::join!(fakes.open(), take_the_port);

    assert!(matches!(opened.err().unwrap(), TunnelError::PortTaken));
    assert_stops(fakes.plugin().await).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn tunnels_opened_at_once_keep_out_of_each_others_way() {
    let mut opening = JoinSet::new();
    for _ in 0..16 {
        opening.spawn(async { Fakes::new("ready.sh").open_ready().await });
    }

    opening.join_all().await;
}

#[tokio::test]
async fn passes_hostile_values_as_plain_text() {
    let fakes = Fakes::new("ready.sh");
    let tunnel = fakes.open_ready().await;

    let port = tunnel.local_address().port().to_string();
    assert_eq!(
        fakes.parameters().await,
        json!({
            "host": [r#"db","x":"y"#],
            "portNumber": ["5432"],
            "localPortNumber": [port],
        })
    );
    let arguments = fakes.read("arguments").await;
    let others: Vec<_> = arguments
        .lines()
        .filter(|line| !line.starts_with("--parameters="))
        .collect();
    assert_eq!(
        others,
        [
            "ssm",
            "start-session",
            "--document-name=AWS-StartPortForwardingSessionToRemoteHost",
            "--target=i-0123456789abcdef0",
            "--profile=--shop",
            "--region=eu-west-1",
        ]
    );
}

#[tokio::test]
async fn fails_at_once_when_aws_exits() {
    let fakes = Fakes::new("exits.sh");
    let started = Instant::now();

    let failed = fakes.open().await.err().unwrap();

    assert!(matches!(failed, TunnelError::SessionEnded));
    assert!(started.elapsed() < Duration::from_secs(5));
    assert_stops(fakes.plugin().await).await;
}

#[tokio::test]
async fn reports_an_expired_session() {
    let failed = Fakes::new("expired.sh").open().await.err().unwrap();

    let TunnelError::AwsSessionExpired { profile } = failed else {
        panic!("{failed:?}");
    };
    assert_eq!(profile, "--shop");
}

#[test]
fn knows_the_ways_aws_says_expired() {
    let cases = [
        (
            "The SSO session associated with this profile has expired or is otherwise invalid.",
            true,
        ),
        (
            "Error loading SSO Token: Token for https://shop.example does not exist",
            true,
        ),
        (
            "An error occurred (ExpiredTokenException) when calling the StartSession operation",
            true,
        ),
        (
            "An error occurred (UnauthorizedException): Session token not found or invalid",
            true,
        ),
        (
            "Your session has expired. Please reauthenticate using 'aws login'.",
            true,
        ),
        (
            "An error occurred (TargetNotConnected) when calling the StartSession operation",
            false,
        ),
        ("", false),
    ];
    for (output, expected) in cases {
        assert_eq!(says_expired(output.as_bytes()), expected, "{output}");
    }
}

#[tokio::test]
async fn reports_which_tool_is_missing() {
    for tool in ["session-manager-plugin", "aws"] {
        let fakes = Fakes::new("ready.sh");
        std::fs::remove_file(fakes.path(tool)).unwrap();

        let failed = fakes.open().await.err().unwrap();

        assert!(matches!(failed, TunnelError::MissingTool(name) if name == tool));
        assert!(!fakes.path("arguments").exists());
    }
}

#[tokio::test(start_paused = true)]
async fn gives_up_when_the_port_never_accepts() {
    let failed = Fakes::new("ready.sh").open().await.err().unwrap();

    assert!(matches!(failed, TunnelError::TimedOut(limit) if limit == Duration::from_secs(30)));
}

#[tokio::test]
async fn dropping_the_tunnel_stops_the_plugin() {
    let fakes = Fakes::new("ready.sh");
    let tunnel = fakes.open_ready().await;
    let plugin = fakes.plugin().await;
    assert!(test_kill_process(plugin).is_ok());

    drop(tunnel);

    assert_stops(plugin).await;
}

#[tokio::test]
async fn cancelling_while_starting_stops_the_plugin() {
    let fakes = Fakes::new("ready.sh");
    let plugin = tokio::select! {
        _ = fakes.open() => panic!("nothing listens on the port"),
        plugin = fakes.plugin() => plugin,
    };

    assert_stops(plugin).await;
}

#[tokio::test]
async fn a_plugin_left_by_aws_is_stopped_too() {
    let fakes = Fakes::new("ready.sh");
    let tunnel = fakes.open_ready().await;
    let plugin = fakes.plugin().await;
    let aws = getpgid(Some(plugin)).unwrap();

    kill_process(aws, Signal::KILL).unwrap();
    timeout(SOON, tunnel.closed()).await.unwrap();
    assert!(test_kill_process(plugin).is_ok());
    // Still a zombie, so its id cannot belong to anyone else yet.
    assert!(test_kill_process(aws).is_ok());

    drop(tunnel);

    assert_stops(plugin).await;
}

#[test]
fn stops_the_plugin_when_the_runtime_shuts_down() {
    let fakes = Fakes::new("ready.sh");
    let outside = Runtime::new().unwrap();
    let owned_by_a_task = Runtime::new().unwrap();
    let plugin = owned_by_a_task.block_on(async {
        let tunnel = fakes.open_ready().await;
        tokio::spawn(async move {
            let _kept = tunnel;
            std::future::pending::<()>().await;
        });
        fakes.plugin().await
    });
    drop(owned_by_a_task);
    outside.block_on(assert_stops(plugin));

    let fakes = Fakes::new("ready.sh");
    let outlived_by_the_tunnel = Runtime::new().unwrap();
    let (tunnel, plugin) = outlived_by_the_tunnel.block_on(async {
        let tunnel = fakes.open_ready().await;
        (tunnel, fakes.plugin().await)
    });
    drop(outlived_by_the_tunnel);
    drop(tunnel);
    outside.block_on(assert_stops(plugin));
}
