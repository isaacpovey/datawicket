use std::{fs, path::Path};

use tempfile::TempDir;

use super::*;

/// A home folder whose files are given as `(path under .ssh, text)`.
fn plan(files: &[(&str, &str)], to: Destination) -> Result<Vec<Hop>, ConfigError> {
    let home = TempDir::new().unwrap();
    for (name, text) in files {
        let path = home.path().join(".ssh").join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    let config = SshConfig {
        home: home.path().to_owned(),
        local_user: "local".to_owned(),
    };
    let planner = Planner {
        config: &config,
        known_hosts: "",
    };
    let Plan { first, rest } = planner.plan(to)?;
    Ok([vec![first], rest].concat())
}

fn to(host: &str) -> Destination {
    Destination {
        host: host.to_owned(),
        ..Destination::default()
    }
}

fn addresses(config: &str, host: &str) -> Vec<String> {
    plan(&[("config", config)], to(host))
        .unwrap()
        .iter()
        .map(|hop| format!("{}@{}:{}", hop.user, hop.address.host, hop.address.port))
        .collect()
}

fn failure(config: &str) -> ConfigError {
    plan(&[("config", config)], to("db")).unwrap_err()
}

#[test]
fn reads_what_openssh_would() {
    let cases = [
        ("", "local@db:22"),
        ("User everywhere\nHost other\nUser no", "everywhere@db:22"),
        (
            "Host d?\nUser first\nHost *\nUser second\nPort 2200",
            "first@db:2200",
        ),
        ("Host * !db\nUser no", "local@db:22"),
        (
            "host=\"db\"\n  hostname = %h.shop.example # why\n",
            "local@db.shop.example:22",
        ),
        ("Host web db\nHostName 10.0.0.1", "local@10.0.0.1:22"),
        ("Match host db user local\nPort 2200", "local@db:2200"),
        (
            "HostName real\nMatch host db\nPort 1\nMatch host real\nPort 2",
            "local@real:2",
        ),
        (
            "HostName real\nMatch originalhost db localuser local\nPort 2",
            "local@real:2",
        ),
        ("Match host other exec \"exit 0\"\nPort 2", "local@db:22"),
        ("Port 2\nMatch exec \"exit 0\"\nPort 3", "local@db:2"),
        (
            "Host *\nForwardAgent yes\nIdentityAgent \"~/a b\"",
            "local@db:22",
        ),
        ("Host other\nInclude missing\nPort zero", "local@db:22"),
    ];
    for (config, expected) in cases {
        assert_eq!(addresses(config, "db"), [expected], "{config}");
    }
}

#[test]
fn orders_jump_hosts_nearest_first() {
    let cases: [(&str, &[&str]); 6] = [
        ("Host db\nProxyJump a", &["local@a:22", "local@db:22"]),
        (
            "Host db\nProxyJump u@a:1,ssh://b:2,[::1]:3",
            &["u@a:1", "local@b:2", "local@::1:3", "local@db:22"],
        ),
        (
            "Host db\nProxyJump a,b\nHost a\nProxyJump c\nHost b\nProxyJump no",
            &["local@c:22", "local@a:22", "local@b:22", "local@db:22"],
        ),
        (
            "Host db\nProxyJump a\nHost a\nHostName 10.0.0.1\nUser ops\nPort 2200",
            &["ops@10.0.0.1:2200", "local@db:22"],
        ),
        (
            "Host db\nProxyJump none\nHost *\nProxyJump a",
            &["local@db:22"],
        ),
        (
            "Host db\nProxyCommand none\nHost *\nProxyJump a",
            &["local@db:22"],
        ),
    ];
    for (config, expected) in cases {
        assert_eq!(addresses(config, "db"), expected, "{config}");
    }
}

#[test]
fn refuses_malformed_lines() {
    let malformed = [
        "Port 0",
        "Port 70000",
        "HostName",
        "HostName a b",
        "Host \"db",
        "ProxyJump a, b",
        "ProxyJump a:x",
        "Match host",
        "Include config",
    ];
    for config in malformed {
        let error = failure(config);
        assert!(
            matches!(error, ConfigError::Malformed { line: 1, .. }),
            "{config}: {error:?}"
        );
    }
}

#[test]
fn refuses_settings_under_conditions_it_does_not_check() {
    let conditional = [
        "Match exec \"exit 0\"\nProxyJump a",
        "Match final\nHostName other",
        "Match !host db\nPort 2",
    ];
    for config in conditional {
        let error = failure(config);
        assert!(
            matches!(error, ConfigError::Conditional { line: 2, .. }),
            "{config}: {error:?}"
        );
    }
}

#[test]
fn refuses_host_names_that_known_hosts_would_read_as_something_else() {
    let hosts = ["\"a b\"", "a,b", "*", "|1|x", "[a]", "@revoked", "#a", "é"];
    for host in hosts {
        let error = plan(&[], to(host)).unwrap_err();
        assert!(
            matches!(error, ConfigError::InvalidHost),
            "{host}: {error:?}"
        );
    }
}

#[test]
fn refuses_routes_it_cannot_follow() {
    assert!(matches!(
        failure("ProxyCommand nc \"%h %p"),
        ConfigError::ProxyCommand { .. }
    ));
    assert!(matches!(
        failure("IdentityFile ~/%k"),
        ConfigError::UnknownToken { .. }
    ));
    assert!(matches!(failure("ProxyJump db"), ConfigError::TooManyJumps));
    assert!(matches!(
        failure("ProxyJump a,b,c,d,e,f,g,h"),
        ConfigError::TooManyJumps
    ));
    assert!(matches!(
        failure(&"#".repeat(2 * 1024 * 1024)),
        ConfigError::Unreadable { .. }
    ));
}

#[test]
fn follows_includes_in_place() {
    let files = [
        (
            "config",
            "Host db\nInclude parts/*\nHost *\nUser last\nPort 9",
        ),
        ("parts/1", "Port 1\nHost other\nUser no\n"),
        ("parts/2", "Port 2\nHost db\nUser included\n"),
        ("parts/.hidden", "Port zero\n"),
        ("parts/folder/3", "Port zero\n"),
    ];
    let hops = plan(&files, to("db")).unwrap();
    assert_eq!(hops[0].user, "included");
    assert_eq!(hops[0].address.port, 1);
    assert_eq!(plan(&files, to("web")).unwrap()[0].address.port, 9);
}

#[test]
fn what_the_person_typed_wins() {
    let config = "User no\nPort 1\nIdentityFile no";
    let typed = Destination {
        host: "db".to_owned(),
        user: Some("typed".to_owned()),
        port: Some(22),
        key: Some(PathBuf::from("/typed")),
    };

    let hops = plan(&[("config", config)], typed).unwrap();

    assert_eq!(hops[0].user, "typed");
    assert_eq!(hops[0].address.port, 22);
    assert_eq!(hops[0].key.as_deref(), Some(Path::new("/typed")));
}

#[test]
fn expands_key_paths() {
    let key = |file: &str| {
        let config = format!("User ops\nHostName real\nIdentityFile {file}");
        let hops = plan(&[("config", &config)], to("db")).unwrap();
        hops[0].key.clone().unwrap()
    };
    assert!(key("~/.ssh/shop").is_absolute());
    assert!(key("~/.ssh/shop").ends_with(".ssh/shop"));
    assert!(key("%d/keys/%r-%h-%u-100%%").ends_with("keys/ops-real-local-100%"));
}
