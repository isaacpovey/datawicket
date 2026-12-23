use std::{fs, path::Path};

use tempfile::TempDir;

use super::*;

/// A home folder whose files are given as `(path under .ssh, text)`.
fn plan(files: &[(&str, &str)], to: Destination) -> Result<Vec<Hop>, TunnelError> {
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
        known_hosts: &KnownHosts::new(home.path().join(".ssh/known_hosts")),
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
    config_error(plan(&[("config", config)], to("db")))
}

fn config_error(planned: Result<Vec<Hop>, TunnelError>) -> ConfigError {
    match planned {
        Err(TunnelError::Config(error)) => error,
        other => panic!("{other:?}"),
    }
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
        (
            "HostName %h.shop.example\nMatch host db.shop.example\nPort 2",
            "local@db.shop.example:2",
        ),
        ("Match host DB originalhost DB\nPort 2", "local@db:2"),
        ("Match host other exec \"exit 0\"\nPort 2", "local@db:22"),
        ("Port 2\nMatch exec \"exit 0\"\nPort 3", "local@db:2"),
        (
            "Host *\nForwardAgent yes\nIdentityAgent \"~/a b\"",
            "local@db:22",
        ),
        ("Host other\nInclude missing\nPort zero", "local@db:22"),
        ("Host 'd*'\nHostName 'one.example'", "local@one.example:22"),
        ("User a\"b c\"d#e", "ab cd#e@db:22"),
        (r#"User a\ b\'c\"d\\e\f"#, r#"a b'c"d\e\f@db:22"#),
        ("Host \"db other\"\nPort 2", "local@db:22"),
        ("Match host=db user='local'\nPort 2", "local@db:2"),
        ("Match user=other host db\nPort 2", "local@db:22"),
        ("Match exec=x host other\nPort 2", "local@db:22"),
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
        "Host 'db",
        "Host d\"b",
        "ProxyJump a, b",
        "ProxyJump a:x",
        "Match host",
        "Match host= db",
        "Include config",
        "HostName %d",
        "HostKeyAlias a b",
        "UserKnownHostsFile",
        &format!("UserKnownHostsFile {}", "/a ".repeat(33)),
        &format!("HostName {}", "a".repeat(5_000)),
        &format!("HostName {}", "%h".repeat(2_049)),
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
        "Match exec \"exit 0\"\nHostKeyAlias a",
        "Match exec \"exit 0\"\nUserKnownHostsFile /a",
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
    let too_long = "a".repeat(254);
    let hosts = [
        "a b", "a,b", "*", "|1|x", "[a]", "@revoked", "#a", "é", &too_long,
    ];
    for host in hosts {
        let error = config_error(plan(&[], to(host)));
        assert!(
            matches!(error, ConfigError::InvalidHost),
            "{host}: {error:?}"
        );
        let error = failure(&format!("HostKeyAlias \"{host}\""));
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
        failure("HostName %h.shop.example\nMatch host db.shop.example\nProxyCommand nc"),
        ConfigError::ProxyCommand { .. }
    ));
    for block in ["Host 'db'", "Host d\"b\"", "Match host=db"] {
        let error = failure(&format!("{block}\nProxyCommand nc"));
        assert!(
            matches!(error, ConfigError::ProxyCommand { .. }),
            "{block}: {error:?}"
        );
    }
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
fn refuses_paths_it_cannot_work_out() {
    let host = "h".repeat(253);
    let long = format!("HostName {host}\nIdentityFile /{}", "%h".repeat(17));
    let configs = [
        "IdentityFile ~/%C",
        "IdentityFile ${HOME}/key",
        &long,
        "UserKnownHostsFile ~/%C",
        "UserKnownHostsFile ${HOME}/hosts",
        "UserKnownHostsFile ~someone/hosts",
        "UserKnownHostsFile hosts",
    ];
    for config in configs {
        let error = failure(config);
        assert!(
            matches!(error, ConfigError::UnusablePath { .. }),
            "{config}: {error:?}"
        );
    }
}

#[test]
fn match_user_means_the_user_asked_for() {
    let users_and_ports = |config: &str, user: &str| {
        let wanted = Destination {
            user: Some(user.to_owned()),
            ..to("db")
        };
        plan(&[("config", config)], wanted)
            .unwrap()
            .into_iter()
            .map(|hop| format!("{}@{}:{}", hop.user, hop.address.host, hop.address.port))
            .collect::<Vec<_>>()
    };

    let for_ops = "User other\nMatch user ops\nProxyJump bastion\nMatch user other\nPort 2";
    assert_eq!(
        users_and_ports(for_ops, "ops"),
        ["other@bastion:2", "ops@db:22"]
    );
    let from_jumps = "Host db\nProxyJump ops@a,web@b,ops@c\nMatch user ops\nPort 2";
    assert_eq!(
        users_and_ports(from_jumps, "web"),
        ["ops@a:2", "web@b:22", "ops@c:2", "web@db:22"]
    );
}

#[test]
fn looks_for_the_host_key_where_openssh_would() {
    let cases = [
        ("Port 2", "known_hosts", "[db]:2", true),
        ("HostName real", "known_hosts", "real", true),
        ("HostName real", "known_hosts", "db", false),
        ("Port 2\nHostKeyAlias Shop", "known_hosts", "shop", true),
        (
            "Port 2\nHostKeyAlias shop",
            "known_hosts",
            "[shop]:2",
            false,
        ),
        ("Port 2\nHostKeyAlias shop", "known_hosts", "[db]:2", false),
        ("UserKnownHostsFile ~/.ssh/b", "known_hosts", "db", true),
        ("UserKnownHostsFile none", "known_hosts", "db", true),
        (
            "UserKnownHostsFile /dev/null ~/.ssh/missing \"%d/.ssh/b\"",
            "b",
            "db",
            true,
        ),
        (
            "HostName real\nUserKnownHostsFile ~/.ssh/%k",
            "db",
            "real",
            true,
        ),
        (
            "HostKeyAlias shop\nUserKnownHostsFile ~/.ssh/%k",
            "shop",
            "shop",
            true,
        ),
    ];
    for (config, file, name, expected) in cases {
        let line = format!("{name} ssh-ed25519 AAAA");
        let hops = plan(&[("config", config), (file, &line)], to("db")).unwrap();
        let is_recorded = hops[0].recorded != RecordedKeys::default();
        assert_eq!(is_recorded, expected, "{config}, {name} in {file}");
    }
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
