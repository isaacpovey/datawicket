use std::{
    io::{Read, Write},
    time::Duration,
};

use datawicket_link::AgentStream;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    time::{sleep, timeout},
};

use crate::support::{App, BRIDGE, LONGEST_WAIT};

async fn has_ended(stream: &mut AgentStream) -> bool {
    let read = timeout(LONGEST_WAIT, stream.read(&mut [0; 1])).await;
    matches!(read, Ok(Ok(0)))
}

#[tokio::test]
async fn bytes_are_copied_both_ways() {
    let app = App::start();
    let mut bridge = app.run(BRIDGE, []);
    let mut agent = app.identify_next().await.unwrap();

    bridge
        .0
        .stdin
        .as_mut()
        .unwrap()
        .write_all(b"question")
        .unwrap();
    let mut question = [0; 8];
    agent.stream.read_exact(&mut question).await.unwrap();
    assert_eq!(&question, b"question");

    agent.stream.write_all(b"answer").await.unwrap();
    let mut answer = [0; 6];
    bridge
        .0
        .stdout
        .as_mut()
        .unwrap()
        .read_exact(&mut answer)
        .unwrap();
    assert_eq!(&answer, b"answer");
}

#[tokio::test]
async fn the_bridge_ends_when_the_agent_closes_its_side() {
    let app = App::start();
    let mut bridge = app.run(BRIDGE, []);
    let mut agent = app.identify_next().await.unwrap();

    drop(bridge.0.stdin.take());
    assert!(bridge.0.wait().unwrap().success());
    assert!(has_ended(&mut agent.stream).await);
}

#[tokio::test]
async fn the_bridge_ends_when_the_app_closes_its_side() {
    let app = App::start();
    let mut bridge = app.run(BRIDGE, []);
    drop(app.identify_next().await.unwrap());

    // Its input is still open here.
    assert!(bridge.0.stdin.is_some());
    let mut output = Vec::new();
    bridge
        .0
        .stdout
        .as_mut()
        .unwrap()
        .read_to_end(&mut output)
        .unwrap();
    assert_eq!(output, b"");
}

#[tokio::test]
async fn the_connection_ends_with_the_agent_even_if_the_bridge_lives_on() {
    let app = App::start();
    let script = app.write("agent.pl", "system $ENV{BRIDGE};");
    let mut perl = app.run_perl(&script);
    let mut agent = app.identify_next().await.unwrap();

    // The bridge keeps running, because its input belongs to this test and not to perl.
    perl.0.kill().unwrap();
    assert!(has_ended(&mut agent.stream).await);
    assert!(agent.stream.write_all(b"late").await.is_err());

    drop(agent);
    let mut output = Vec::new();
    perl.0
        .stdout
        .as_mut()
        .unwrap()
        .read_to_end(&mut output)
        .unwrap();
    assert_eq!(output, b"");
}

#[tokio::test]
async fn the_connection_ends_when_the_agent_runs_another_program() {
    let app = App::start();
    let script = app.write(
        "agent.pl",
        r#"
        unless (fork) { exec $ENV{BRIDGE} }
        select undef, undef, undef, 0.01 until -e "$0.go";
        exec "/bin/sleep", "60";
        "#,
    );
    let _perl = app.run_perl(&script);
    let mut agent = app.identify_next().await.unwrap();

    app.write("agent.pl.go", "");
    assert!(has_ended(&mut agent.stream).await);
    assert!(agent.stream.write_all(b"late").await.is_err());
}

#[tokio::test]
async fn a_blocked_write_ends_with_the_agent() {
    let app = App::start();
    let script = app.write("agent.pl", "system $ENV{BRIDGE};");
    let mut perl = app.run_perl(&script);
    let mut agent = app.identify_next().await.unwrap();

    // Nobody reads what the bridge passes on, so this fills every buffer on the way and waits.
    let writing = tokio::spawn(async move {
        let written = agent.stream.write_all(&[0; 16 * 1024 * 1024]).await;
        (written, agent)
    });
    sleep(Duration::from_millis(300)).await;
    assert!(!writing.is_finished());

    perl.0.kill().unwrap();
    let (written, _agent) = timeout(LONGEST_WAIT, writing).await.unwrap().unwrap();
    assert!(written.is_err());
}
