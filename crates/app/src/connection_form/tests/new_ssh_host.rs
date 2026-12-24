//! Against a real SSH server, as only one can show a host key.

use std::{path::Path, process::Command, time::Duration};

use datawicket_core::connection::{Connection, EngineId, Environment, Route};
use gpui::TestAppContext;
use tempfile::TempDir;
use testcontainers::{
    ContainerAsync, GenericImage, ImageExt, core::IntoContainerPort, runners::AsyncRunner,
};
use tokio::{
    io::AsyncReadExt,
    net::TcpStream,
    runtime::Runtime,
    time::{sleep, timeout},
};

use super::form::{Opened, open};
use crate::{
    connection_form::{Subject, trouble::Remedy},
    test_world::{World, connection},
};

const LOCALHOST: &str = "127.0.0.1";
const PORT: u16 = 2222;
const MEMORY_BYTES: i64 = 96 * 1024 * 1024;
const CPU_NANOS: i64 = 500_000_000;
const START_TIME: Duration = Duration::from_secs(60);
const PASSPHRASE: &str = "correct horse battery";

const START_SSH: &str = r#"
umask 077
mkdir -p /root/.ssh
echo "$AUTHORIZED_KEY" > /root/.ssh/authorized_keys
ssh-keygen -q -t ed25519 -N "" -f /tmp/host_key
exec /usr/sbin/sshd -D -p 2222 -h /tmp/host_key -o AllowTcpForwarding=yes
"#;

struct SshServer {
    _container: ContainerAsync<GenericImage>,
    port: u16,
}

impl SshServer {
    async fn start(authorized_key: String) -> Self {
        let container = GenericImage::new("testcontainers/sshd", "1.3.0")
            .with_exposed_port(PORT.tcp())
            .with_env_var("AUTHORIZED_KEY", authorized_key)
            .with_cmd([START_SSH])
            .with_host_config_modifier(|host| {
                host.memory = Some(MEMORY_BYTES);
                host.nano_cpus = Some(CPU_NANOS);
            })
            .start()
            .await
            .unwrap();
        let port = container.get_host_port_ipv4(PORT).await.unwrap();
        timeout(START_TIME, wait_for_greeting(port)).await.unwrap();
        Self {
            _container: container,
            port,
        }
    }
}

/// The port answers before the server does, because Docker listens on it.
async fn wait_for_greeting(port: u16) {
    while !greets(port).await {
        sleep(Duration::from_millis(100)).await;
    }
}

async fn greets(port: u16) -> bool {
    let Ok(mut stream) = TcpStream::connect((LOCALHOST, port)).await else {
        return false;
    };
    let mut greeting = [0; 4];
    stream.read_exact(&mut greeting).await.is_ok() && &greeting == b"SSH-"
}

/// Answers with the public key.
fn make_locked_key(path: &Path) -> String {
    let made = Command::new("ssh-keygen")
        .args(["-q", "-t", "ed25519", "-N", PASSPHRASE, "-C", "test", "-f"])
        .arg(path)
        .status()
        .unwrap();
    assert!(made.success());
    std::fs::read_to_string(path.with_extension("pub")).unwrap()
}

impl Opened<'_> {
    fn remedy(&mut self) -> Option<Remedy> {
        self.read(|form, _| form.trouble.clone().and_then(|it| it.remedy))
    }

    #[track_caller]
    fn answer_with(&mut self, passphrase: &str) {
        self.cx.simulate_input(passphrase);
        self.cx.simulate_keystrokes("enter");
        self.wait_for_the_end();
    }
}

#[gpui::test]
#[cfg_attr(not(feature = "integration"), ignore = "it starts a container")]
fn a_new_ssh_host_is_asked_about_and_then_the_locked_key(cx: &mut TestAppContext) {
    let keys = TempDir::new().unwrap();
    let key = keys.path().join("key");
    let runtime = Runtime::new().unwrap();
    // Dropping the container needs it.
    let _entered = runtime.enter();
    let server = runtime.block_on(SshServer::start(make_locked_key(&key)));
    let saved = Connection {
        engine: EngineId("postgres".to_owned()),
        route: Route::Ssh {
            host: LOCALHOST.to_owned(),
            port: server.port,
            user: "root".to_owned(),
            key: Some(key.clone()),
        },
        ..connection(Environment::Development)
    };
    let subject = Subject::Saved(saved.id);
    let world = World::with_urls(vec![saved]);
    let known_hosts = world.folder.path().join(".ssh/known_hosts");
    let mut it = open(world, subject, cx);

    it.test();
    let Some(Remedy::TrustHost(host_key)) = it.remedy() else {
        panic!("it did not ask about the host");
    };
    assert!(host_key.fingerprint().starts_with("SHA256:"));
    assert!(!known_hosts.exists());

    it.form.update_in(it.cx, |form, window, cx| {
        form.apply(Remedy::TrustHost(host_key), (window, cx));
    });
    let is_locked = Some(Remedy::UnlockKey(key));
    it.wait_for_the_end();
    assert_eq!(it.remedy(), is_locked);
    let known = std::fs::read_to_string(&known_hosts).unwrap();
    assert!(known.contains(&format!("[{LOCALHOST}]:{}", server.port)));

    it.answer_with("not it");
    assert_eq!(it.remedy(), is_locked);
    assert!(!it.has_passed());

    it.answer_with(PASSPHRASE);
    assert!(it.has_passed());
}
