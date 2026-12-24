//! On its own, and one test at a time, because these look for processes left behind.

use std::{
    env,
    io::{self, Read},
    os::unix::net::UnixStream,
    process::{self, Command, Stdio},
    time::Duration,
};

use datawicket_js::{ScriptError, ScriptEvent, ScriptRequest, run};
use tokio::{
    sync::{Mutex, mpsc::Receiver},
    time::{Instant, sleep, timeout},
};
use tokio_util::sync::CancellationToken;

static ALONE: Mutex<()> = Mutex::const_new(());

/// Never asks whether it should stop.
const ENDLESS: &str =
    "print('busy'); [].concat({ length: 2 ** 53 - 1, [Symbol.isConcatSpreadable]: true })";
const TIME_LIMIT: Duration = Duration::from_secs(20);
const PROMPTLY: Duration = Duration::from_millis(500);

fn request(source: &str) -> ScriptRequest {
    ScriptRequest {
        source: source.to_owned(),
        globals: Vec::new(),
        time_limit: TIME_LIMIT,
        cancel: CancellationToken::new(),
    }
}

async fn all_events(mut events: Receiver<ScriptEvent>) -> Vec<ScriptEvent> {
    let mut all = Vec::new();
    while let Some(event) = events.recv().await {
        all.push(event);
    }
    all
}

fn printed(text: &str) -> ScriptEvent {
    ScriptEvent::Print(text.to_owned())
}

async fn assert_a_script_runs() {
    let events = all_events(run(request("print('here')"))).await;
    assert_eq!(events, [printed("here"), ScriptEvent::Finished(Ok(()))]);
}

fn output(program: &str, arguments: &[&str]) -> io::Result<String> {
    let output = Command::new(program).args(arguments).output()?;
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// The script programs that `app` started and that still exist.
fn script_programs_of(app: u32) -> io::Result<Vec<String>> {
    let mut programs = Vec::new();
    // One of them is `pgrep`
    for id in output("/usr/bin/pgrep", &["-P", &app.to_string()])?.lines() {
        if name_of(id)?.contains("datawicket-scri") {
            programs.push(id.to_owned());
        }
    }
    Ok(programs)
}

/// Empty once the process is gone.
fn name_of(process: &str) -> io::Result<String> {
    output("/bin/ps", &["-o", "comm=", "-p", process])
}

#[tokio::test(flavor = "multi_thread")]
async fn a_script_that_overflows_the_stack_ends_itself_and_not_the_app() {
    let _alone = ALONE.lock().await;
    let source = "print('before');
        let it = [1].values();
        for (let i = 0; i < 50000; i++) it = it.map(x => x);
        it.next()";
    let events = all_events(run(request(source))).await;
    assert_eq!(
        events,
        [
            printed("before"),
            ScriptEvent::Finished(Err(ScriptError::EngineFailed))
        ]
    );
    assert_eq!(script_programs_of(process::id()).unwrap(), [""; 0]);
    assert_a_script_runs().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_built_in_that_never_returns_ends_at_the_time_limit() {
    let _alone = ALONE.lock().await;
    // The first start of a new program can take as long as the limit below
    assert_a_script_runs().await;
    let time_limit = Duration::from_millis(300);
    let started = Instant::now();
    let events = all_events(run(ScriptRequest {
        time_limit,
        ..request(ENDLESS)
    }))
    .await;

    let timed_out = ScriptEvent::Finished(Err(ScriptError::TimedOut(time_limit)));
    assert_eq!(events, [printed("busy"), timed_out]);
    assert!(started.elapsed() < time_limit + PROMPTLY);
    assert_eq!(script_programs_of(process::id()).unwrap(), [""; 0]);
    assert_a_script_runs().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_hundred_endless_scripts_leave_no_process() {
    let _alone = ALONE.lock().await;
    for _ in 0..100 {
        let request = request(ENDLESS);
        let cancel = request.cancel.clone();
        let mut events = run(request);
        assert_eq!(events.recv().await, Some(printed("busy")));
        cancel.cancel();
        let cancelled = ScriptEvent::Finished(Err(ScriptError::Cancelled));
        assert_eq!(all_events(events).await, [cancelled]);
        assert_eq!(script_programs_of(process::id()).unwrap(), [""; 0]);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_script_nobody_reads_leaves_no_process() {
    let _alone = ALONE.lock().await;
    let mut events = run(request(ENDLESS));
    assert_eq!(events.recv().await, Some(printed("busy")));
    assert_eq!(script_programs_of(process::id()).unwrap().len(), 1);
    drop(events);
    let gone = async {
        while !script_programs_of(process::id()).unwrap().is_empty() {
            sleep(Duration::from_millis(10)).await;
        }
    };
    timeout(PROMPTLY, gone).await.unwrap();
}

/// Started by the next test, which kills it.
#[ignore = "runs a script without end"]
#[tokio::test(flavor = "multi_thread")]
async fn stands_in_for_an_app_that_dies() {
    all_events(run(request(ENDLESS))).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_script_ends_when_the_app_dies() {
    let _alone = ALONE.lock().await;
    let mut app = Command::new(env::current_exe().unwrap())
        .args(["--ignored", "--exact", "stands_in_for_an_app_that_dies"])
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    let started = Instant::now();
    let script = loop {
        assert!(started.elapsed() < TIME_LIMIT, "no script was started");
        if let [script] = script_programs_of(app.id()).unwrap().as_slice() {
            break script.clone();
        }
        sleep(Duration::from_millis(10)).await;
    };
    // So that it is inside the built-in
    sleep(Duration::from_millis(300)).await;
    assert!(!name_of(&script).unwrap().is_empty());

    app.kill().unwrap();
    app.wait().unwrap();
    let gone = async {
        while !name_of(&script).unwrap().is_empty() {
            sleep(Duration::from_millis(10)).await;
        }
    };
    timeout(PROMPTLY, gone).await.unwrap();
}

/// macOS opens a socket and only then keeps it from new programs, so one can slip through.
#[tokio::test(flavor = "multi_thread")]
async fn a_script_keeps_no_file_that_the_app_left_open() {
    let _alone = ALONE.lock().await;
    let (mut database, connection) = UnixStream::pair().unwrap();
    database.set_read_timeout(Some(PROMPTLY)).unwrap();
    rustix::io::fcntl_setfd(&connection, rustix::io::FdFlags::empty()).unwrap();
    let request = request(ENDLESS);
    let cancel = request.cancel.clone();
    let mut events = run(request);
    assert_eq!(events.recv().await, Some(printed("busy")));

    drop(connection);
    let left = database.read(&mut [0]);
    cancel.cancel();
    all_events(events).await;
    assert_eq!(left.unwrap(), 0, "the script still has the connection");
}

#[tokio::test(flavor = "multi_thread")]
async fn dates_are_in_the_zone_of_the_user() {
    let _alone = ALONE.lock().await;
    // Half a year apart, for zones with summer time
    for seconds in ["1750000000", "1765000000"] {
        let at = format!("@{seconds}");
        let moment = match cfg!(target_os = "macos") {
            true => ["-r", seconds],
            false => ["-d", &at],
        };
        let expected = Command::new("/bin/date")
            .args(moment)
            .arg("+%Y-%m-%d %H:%M %z")
            .env_remove("TZ")
            .output()
            .unwrap();
        let source = format!(
            "const two = n => String(n).padStart(2, '0'), d = new Date({seconds}000);
            const zone = -d.getTimezoneOffset(), size = Math.abs(zone);
            print(`${{d.getFullYear()}}-${{two(d.getMonth() + 1)}}-${{two(d.getDate())}} ` +
                `${{two(d.getHours())}}:${{two(d.getMinutes())}} ` +
                (zone < 0 ? '-' : '+') + two(Math.floor(size / 60)) + two(size % 60));"
        );
        let events = all_events(run(request(&source))).await;
        let expected = String::from_utf8(expected.stdout).unwrap();
        assert_eq!(events[0], printed(expected.trim()));
    }
}
