use std::{ffi::OsStr, fs, os::unix::net::UnixStream};

use datawicket_link::{IdentityError, TrustedBridge};

use crate::support::{App, BRIDGE};

#[tokio::test]
async fn a_program_that_connects_without_the_bridge_is_refused() {
    let app = App::start();
    let _direct = UnixStream::connect(app.path("datawicket.sock")).unwrap();
    assert!(matches!(
        app.identify_next().await,
        Err(IdentityError::NotOurBridge)
    ));
}

#[tokio::test]
async fn a_copy_of_the_bridge_elsewhere_is_refused() {
    let app = App::start();
    let copy = app.path("datawicket-mcp");
    fs::copy(BRIDGE, &copy).unwrap();
    let _running = app.run(copy, []);
    assert!(matches!(
        app.identify_next().await,
        Err(IdentityError::NotOurBridge)
    ));
}

#[tokio::test]
async fn an_app_with_a_team_refuses_a_bridge_that_team_did_not_sign() {
    let app = App::trusting(TrustedBridge::SignedBy {
        team: "ABCDE12345".to_owned(),
    });
    let _running = app.run(BRIDGE, []);
    assert!(matches!(
        app.identify_next().await,
        Err(IdentityError::NotOurBridge)
    ));
}

#[tokio::test]
async fn a_bridge_whose_parent_has_ended_is_refused() {
    let app = App::start();
    let script = app.write(
        "agent.pl",
        r#"
        exit if fork;
        select undef, undef, undef, 0.01 while getppid != 1;
        exec $ENV{BRIDGE};
        "#,
    );
    let _running = app.run_perl(&script);
    assert!(matches!(
        app.identify_next().await,
        Err(IdentityError::AgentGone)
    ));
}

/// The parent of the bridge has the right process id, but is not what started it.
#[tokio::test]
async fn a_program_that_turned_into_another_one_is_refused() {
    let app = App::start();
    let script = app.write(
        "agent.pl",
        r#"
        pipe my $reader, my $writer;
        if (fork) { exec "/bin/sleep", "60" }
        close $writer;
        <$reader>; # ends when the parent has become `sleep`, which closes its pipe
        exec $ENV{BRIDGE};
        "#,
    );
    let _running = app.run_perl(&script);
    assert!(matches!(
        app.identify_next().await,
        Err(IdentityError::ProcessChanged)
    ));
}

#[tokio::test]
async fn a_macos_tool_is_not_an_agent() {
    let app = App::start();
    let _running = app.run("/usr/bin/time", [OsStr::new(BRIDGE)]);
    assert!(matches!(
        app.identify_next().await,
        Err(IdentityError::SystemTool)
    ));
}

#[tokio::test]
async fn at_most_eight_shells_are_skipped() {
    let app = App::start();
    let script = app.write(
        "nested.sh",
        r#"[ "$1" -eq 1 ] && { "$BRIDGE"; exit; }; /bin/bash "$0" $(($1 - 1)); true"#,
    );
    let start = |shells| app.run("/bin/bash", [script.as_os_str(), OsStr::new(shells)]);

    let _eight = start("8");
    assert!(app.identify_next().await.is_ok());
    let _nine = start("9");
    assert!(matches!(
        app.identify_next().await,
        Err(IdentityError::TooManyShells)
    ));
}
