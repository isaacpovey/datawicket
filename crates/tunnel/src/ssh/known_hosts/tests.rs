use std::os::unix::fs::PermissionsExt;

use russh::keys::ssh_key::EcdsaCurve;
use tempfile::TempDir;

use super::*;
use crate::{AwsTools, TunnelSettings, Tunnels};

const SHOWN: &str =
    "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAILIG2T/B0l0gaqj3puu510tu9N1OkQ4znY3LYuEm5zCF";
const OTHER: &str =
    "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIJdD7y3aLq454yWBdwLWbieU1ebz9/cu7/QEXn9OIeZJ";
/// `example.com` as `ssh-keygen -H` writes it.
const HASHED: &str = "|1|O33ESRMWPVkMYIwJ1Uw+n877jTo=|nuuC5vEqXlEZ/8BXQR7m619W6Ak=";

fn shown(port: u16) -> HostKey {
    let host = HostPort {
        host: "example.com".to_owned(),
        port,
    };
    HostKey {
        recorded_name: recorded_name(&host),
        host,
        key: PublicKey::from_openssh(SHOWN).unwrap(),
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Answer {
    Trusted,
    Unknown,
    Changed,
    Revoked,
}

fn answer(known_hosts: &str, key: HostKey) -> Answer {
    match RecordedKeys::find(known_hosts, &key.recorded_name).verify(key) {
        Ok(()) => Answer::Trusted,
        Err(TunnelError::UnknownHost(_)) => Answer::Unknown,
        Err(TunnelError::HostKeyChanged { .. }) => Answer::Changed,
        Err(TunnelError::HostKeyRevoked { .. }) => Answer::Revoked,
        Err(other) => panic!("{other:?}"),
    }
}

#[test]
fn a_different_key_on_record_is_never_unknown() {
    use Answer::{Changed, Revoked, Trusted, Unknown};
    let cases = [
        (String::new(), Unknown),
        (format!("other.com {OTHER}"), Unknown),
        (format!("example.com {SHOWN}"), Trusted),
        (
            format!("  Example.COM,10.0.0.1\t{SHOWN} a comment"),
            Trusted,
        ),
        (format!("example.com {OTHER}"), Changed),
        (format!("# example.com {OTHER}"), Unknown),
        (format!("#example.com {OTHER}"), Unknown),
        (format!("*.com {OTHER}"), Changed),
        (format!("*.com,!example.com {OTHER}"), Unknown),
        (format!("{HASHED} {SHOWN}"), Trusted),
        (format!("{HASHED} {OTHER}"), Changed),
        (format!("other.com {SHOWN}\n{HASHED} {OTHER}"), Changed),
        (format!("example.com {OTHER}\n{HASHED} {SHOWN}"), Trusted),
        (
            "example.com ssh-dss AAAAB3NzaC1kc3MAAACB".to_owned(),
            Changed,
        ),
        ("example.com some-new-type not/base64!".to_owned(), Changed),
        (format!("@revoked * {SHOWN}\nexample.com {SHOWN}"), Revoked),
        (format!("@revoked * {OTHER}\nexample.com {SHOWN}"), Trusted),
        (format!("@cert-authority *.com {OTHER}"), Unknown),
        (format!("[example.com]:2222 {OTHER}"), Unknown),
    ];
    for (known_hosts, expected) in cases {
        assert_eq!(answer(&known_hosts, shown(22)), expected, "{known_hosts}");
    }
}

#[test]
fn another_port_is_another_host() {
    let on_2222 = format!("[example.com]:2222 {OTHER}\nexample.com {SHOWN}");
    assert_eq!(answer(&on_2222, shown(2222)), Answer::Changed);
    assert_eq!(answer(&on_2222, shown(22)), Answer::Trusted);
    assert_eq!(answer(&on_2222, shown(2223)), Answer::Unknown);
}

#[test]
fn asks_for_recorded_key_types_first() {
    let recorded = RecordedKeys::find("example.com ssh-rsa AAAA", "example.com");
    let rsa = |hash| Algorithm::Rsa { hash: Some(hash) };
    let ecdsa = Algorithm::Ecdsa {
        curve: EcdsaCurve::NistP256,
    };
    assert_eq!(
        recorded.preferred(&[
            Algorithm::Ed25519,
            rsa(HashAlg::Sha512),
            ecdsa.clone(),
            rsa(HashAlg::Sha256),
        ]),
        [
            rsa(HashAlg::Sha512),
            rsa(HashAlg::Sha256),
            Algorithm::Ed25519,
            ecdsa,
        ]
    );
}

#[test]
fn trusting_adds_one_private_line() {
    let home = TempDir::new().unwrap();
    let path = home.path().join(".ssh/known_hosts");
    let known_hosts = KnownHosts::new(path.clone());
    let mode = |path: &Path| path.metadata().unwrap().permissions().mode() & 0o777;

    known_hosts.trust(shown(2222)).unwrap();
    known_hosts.trust(shown(2222)).unwrap();

    let line = format!("[example.com]:2222 {SHOWN}\n");
    assert_eq!(known_hosts.read().unwrap(), line);
    assert_eq!(mode(&path), 0o600);
    assert_eq!(mode(path.parent().unwrap()), 0o700);
}

#[test]
fn trusting_keeps_an_unfinished_last_line() {
    let home = TempDir::new().unwrap();
    let path = home.path().join("known_hosts");
    std::fs::write(&path, format!("other.com {OTHER}")).unwrap();
    let known_hosts = KnownHosts::new(path);

    known_hosts.trust(shown(22)).unwrap();

    let expected = format!("other.com {OTHER}\nexample.com {SHOWN}\n");
    assert_eq!(known_hosts.read().unwrap(), expected);
}

#[tokio::test(flavor = "multi_thread")]
async fn only_one_of_two_keys_trusted_at_once_is_recorded() {
    let home = TempDir::new().unwrap();
    let path = home.path().join(".ssh/known_hosts");
    std::fs::create_dir(path.parent().unwrap()).unwrap();
    // Reading this takes long enough for the two to overlap.
    std::fs::write(&path, format!("other.com {OTHER}\n").repeat(20_000)).unwrap();
    let tunnels = Tunnels::new(TunnelSettings {
        home: home.path().to_owned(),
        local_user: String::new(),
        ssh_agent: None,
        aws_tools: AwsTools {
            aws: PathBuf::new(),
            session_manager_plugin: PathBuf::new(),
        },
    });
    let other = HostKey {
        key: PublicKey::from_openssh(OTHER).unwrap(),
        ..shown(22)
    };

    let (first, second) = tokio::join!(tunnels.trust_host(shown(22)), tunnels.trust_host(other));

    let (trusted, refused): (Vec<_>, Vec<_>) = [first, second].into_iter().partition(Result::is_ok);
    assert_eq!(trusted.len(), 1);
    assert!(matches!(
        refused[..],
        [Err(TunnelError::HostKeyChanged { .. })]
    ));
    let recorded = std::fs::read_to_string(path).unwrap();
    assert_eq!(recorded.matches("example.com").count(), 1);
}

#[test]
fn an_unreadable_file_is_not_an_empty_one() {
    let home = TempDir::new().unwrap();
    let too_large = home.path().join("too_large");
    let file = std::fs::File::create(&too_large).unwrap();
    file.set_len(MAX_BYTES + 1).unwrap();
    let missing = KnownHosts::new(home.path().join("missing"));
    let folder = KnownHosts::new(home.path().to_owned());

    assert_eq!(missing.read_with(&[]).unwrap(), "");
    for unusable in [
        folder.read_with(&[]).map(drop),
        folder.trust(shown(22)),
        missing.read_with(&[too_large]).map(drop),
    ] {
        assert!(matches!(unusable, Err(TunnelError::KnownHosts { .. })));
    }
}
