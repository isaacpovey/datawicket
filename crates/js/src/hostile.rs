//! Plays a script that took over its program: it can say anything to the app. The public
//! interface has no way to do that.

use std::{
    fs::{self, Permissions},
    os::unix::fs::PermissionsExt,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use async_trait::async_trait;
use datawicket_core::{
    engine::{EngineError, Refusal},
    value::Value,
};
use tempfile::TempDir;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::UnixStream,
    sync::mpsc::{self, Receiver},
    task::JoinHandle,
    time::{Instant, timeout},
};
use tokio_util::sync::CancellationToken;

use crate::{
    conversation::Conversation,
    error::{ScriptError, StartError},
    host::{Global, HostCall, HostClass, HostError, HostObject, Method, Reply},
    limits::{BUILD, LIVE_OBJECT_LIMIT, LONGEST_MESSAGE, MESSAGE_LIMIT_BYTES, MESSAGE_LIMIT_CHARS},
    run::{ScriptEvent, ScriptRequest, run_in},
    wire::{
        Asked, Failure, FromChild, Handle, LENGTH_BYTES, Question, Room, SentObject, SentReply,
        ToChild, decode, frame,
    },
};

const SOURCE: &str = "shop.é()";
const TEST_LIMIT: Duration = Duration::from_secs(30);
const SHOP: Handle = Handle(0);

const fn method(name: &'static str) -> Method {
    Method {
        name,
        parameters: &[],
    }
}

static CLASS: HostClass = HostClass {
    name: "Shop",
    methods: &[
        method("echo"),
        method("refuse"),
        method("open"),
        method("wait"),
    ],
    member: Some("member"),
    next_item: Some("next"),
    result: None,
};
const ECHO: Asked = Asked::Method(0);
const REFUSE: Asked = Asked::Method(1);
const OPEN: Asked = Asked::Method(2);
const WAIT: Asked = Asked::Method(3);

#[derive(Default)]
struct Asks {
    methods: Mutex<Vec<&'static str>>,
    abandoned: AtomicUsize,
}

struct Shop(Arc<Asks>);

struct Abandoned<'a>(&'a AtomicUsize);

impl Drop for Abandoned<'_> {
    fn drop(&mut self) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}

#[async_trait]
impl HostObject for Shop {
    fn class(&self) -> &'static HostClass {
        &CLASS
    }

    async fn call(&self, call: HostCall) -> Result<Reply, HostError> {
        self.0.methods.lock().unwrap().push(call.method);
        match call.method {
            "refuse" => Err(HostError::Stop(Refusal::Denied.into())),
            "open" => Ok(Reply::Object(Arc::new(Self(Arc::clone(&self.0))))),
            "wait" => {
                let _abandoned = Abandoned(&self.0.abandoned);
                std::future::pending().await
            }
            _ => Ok(Reply::Undefined),
        }
    }
}

fn shop(asks: &Arc<Asks>) -> Vec<Global> {
    vec![Global::Object {
        name: "shop",
        object: Arc::new(Shop(Arc::clone(asks))),
    }]
}

struct Hijacked {
    app: UnixStream,
    asks: Arc<Asks>,
    events: Receiver<ScriptEvent>,
    outcome: JoinHandle<Result<(), ScriptError>>,
}

impl Hijacked {
    /// Has not greeted the app yet.
    fn silent() -> Self {
        let (app, script) = UnixStream::pair().unwrap();
        let asks = Arc::<Asks>::default();
        let globals = shop(&asks);
        let (sender, events) = mpsc::channel(1024);
        let outcome = tokio::spawn(async move {
            Conversation::over(script, SOURCE, &sender)
                .hold(globals)
                .await
        });
        Self {
            app,
            asks,
            events,
            outcome,
        }
    }

    async fn greeted() -> Self {
        let mut hijacked = Self::silent();
        hijacked.say(&FromChild::Hello(BUILD)).await;
        let ToChild::Start { source, .. } = hijacked.hear().await else {
            panic!("the app did not start the script");
        };
        assert_eq!(source, SOURCE);
        hijacked
    }

    async fn say(&mut self, message: &FromChild) {
        self.app.write_all(&frame(message)).await.unwrap();
    }

    async fn hear(&mut self) -> ToChild {
        let mut length = [0; LENGTH_BYTES];
        self.app.read_exact(&mut length).await.unwrap();
        let mut content = vec![0; usize::from_le_bytes(length)];
        self.app.read_exact(&mut content).await.unwrap();
        let room = Room {
            bytes: usize::MAX,
            levels: usize::MAX,
        };
        decode(&content, room).unwrap()
    }

    /// What the app makes of it once it stops listening by itself.
    async fn end(self) -> Ended {
        let outcome = timeout(TEST_LIMIT, self.outcome).await.unwrap().unwrap();
        let mut events = self.events;
        let mut shown = Vec::new();
        while let Some(event) = events.recv().await {
            shown.push(event);
        }
        let methods = self.asks.methods.lock().unwrap().clone();
        assert_eq!(Arc::strong_count(&self.asks), 1, "an object was kept");
        Ended {
            outcome,
            shown,
            methods,
        }
    }
}

struct Ended {
    outcome: Result<(), ScriptError>,
    shown: Vec<ScriptEvent>,
    methods: Vec<&'static str>,
}

fn call(object: Handle, asked: Asked, arguments: &[Value]) -> FromChild {
    let arguments = arguments.to_vec();
    FromChild::Call {
        object,
        question: Question { asked, arguments },
    }
}

fn text(text: &str) -> Value {
    Value::Text(text.to_owned())
}

fn framed(content: &[u8]) -> Vec<u8> {
    [&content.len().to_le_bytes(), content].concat()
}

/// A value inside a message that is fine otherwise.
fn result(value: &[u8]) -> Vec<u8> {
    let start = 0_usize.to_le_bytes();
    let end = 4_usize.to_le_bytes();
    framed(&[&[4], &start[..], &end[..], value].concat())
}

fn count(count: usize) -> [u8; LENGTH_BYTES] {
    count.to_le_bytes()
}

const NULL: u8 = 0;
const TEXT: u8 = 6;
const DATE: u8 = 9;
const TIME: u8 = 10;
const TIMESTAMP_TZ: u8 = 12;
const ARRAY: u8 = 15;

fn nested(levels: usize) -> Vec<u8> {
    let inner = [&[ARRAY], &count(1)[..]].concat();
    [inner.repeat(levels), vec![NULL]].concat()
}

async fn assert_malformed(name: &str, message: &[u8]) {
    let mut hijacked = Hijacked::greeted().await;
    let started = Instant::now();
    // The app may hang up before it got everything
    drop(hijacked.app.write_all(message).await);
    let ended = hijacked.end().await;
    assert!(started.elapsed() < LONGEST_MESSAGE, "{name}");
    assert_eq!(ended.outcome, Err(ScriptError::EngineFailed), "{name}");
    assert_eq!(ended.shown, [], "{name}");
}

#[tokio::test]
async fn messages_that_are_not_well_formed_end_the_script() {
    let print = |length: usize, text: &[u8]| framed(&[&[3], &count(length)[..], text].concat());
    for (name, message) in [
        ("empty", framed(&[])),
        ("unknown kind", framed(&[7])),
        ("no content", framed(&[3])),
        ("something after the end", print(0, &[0])),
        ("text shorter than it says", print(9, b"x")),
        ("text of any length", print(usize::MAX, &[])),
        ("broken text", print(1, &[0xff])),
        ("a flag of 2", framed(&[6, 2])),
        ("unknown failure", framed(&[6, 1, 5])),
        ("too long", count(MESSAGE_LIMIT_BYTES + 1).to_vec()),
        ("as long as can be said", count(usize::MAX).to_vec()),
        ("a second greeting", frame(&FromChild::Hello(BUILD))),
    ] {
        assert_malformed(name, &message).await;
    }
}

#[tokio::test]
async fn values_that_are_not_well_formed_end_the_script() {
    let list = |length: usize, rest: &[u8]| [&[ARRAY], &count(length)[..], rest].concat();
    let moment = |nanoseconds: i128, offset: i32| {
        let nanoseconds = nanoseconds.to_le_bytes();
        [&[TIMESTAMP_TZ], &nanoseconds[..], &offset.to_le_bytes()].concat()
    };
    let last_second = 253_402_300_799 * 1_000_000_000;
    for (name, value) in [
        ("none", Vec::new()),
        ("unknown", vec![18]),
        ("101 levels", nested(101)),
        ("a million levels", nested(1_000_000)),
        ("a list of any length", list(usize::MAX, &[])),
        ("a list that takes 10 GB", list(1 << 28, &[NULL; 99])),
        (
            "small when sent, large when kept",
            list(1 << 22, &vec![NULL; 1 << 22]),
        ),
        (
            "no such day",
            [&[DATE], &i32::MAX.to_le_bytes()[..]].concat(),
        ),
        ("no such time", vec![TIME, 24, 0, 0, 0, 0, 0, 0]),
        ("no such moment", moment(i128::MAX, 0)),
        ("no such offset", moment(0, i32::MAX)),
        (
            "an offset that leaves the calendar",
            moment(last_second, 3600),
        ),
    ] {
        assert_malformed(name, &result(&value)).await;
    }
}

/// Shows that the messages of the test before are fine but for the value.
#[tokio::test]
async fn values_that_are_well_formed_are_shown() {
    let mut honest = Hijacked::greeted().await;
    let text = [&[TEXT], &count(1)[..], b"x"].concat();
    for value in [text, nested(99), vec![TIME, 23, 0, 0, 0, 0, 0, 0]] {
        honest.app.write_all(&result(&value)).await.unwrap();
    }
    honest.say(&FromChild::Finished(Ok(()))).await;
    let ended = honest.end().await;
    assert_eq!(ended.outcome, Ok(()));
    assert_eq!(ended.shown.len(), 3);
}

#[tokio::test]
async fn calls_the_script_has_no_right_to_reach_no_object() {
    let cases = [
        ("unknown object", call(Handle(1), ECHO, &[])),
        ("any object", call(Handle(u64::MAX), ECHO, &[])),
        ("unknown method", call(SHOP, Asked::Method(4), &[])),
        ("any method", call(SHOP, Asked::Method(usize::MAX), &[])),
        ("a member without a name", call(SHOP, Asked::Member, &[])),
        (
            "a member that is a number",
            call(SHOP, Asked::Member, &[Value::Int32(1)]),
        ),
        (
            "a member of two names",
            call(SHOP, Asked::Member, &[text("a"), text("b")]),
        ),
        (
            "a member that await asks for",
            call(SHOP, Asked::Member, &[text("then")]),
        ),
        (
            "an item that is chosen",
            call(SHOP, Asked::NextItem, &[Value::Null]),
        ),
        ("letting go of nothing", FromChild::Release(Handle(1))),
        (
            "the result of an object without one",
            FromChild::HostResult {
                label: 0..4,
                object: SHOP,
            },
        ),
        (
            "the result of an unknown object",
            FromChild::HostResult {
                label: 0..4,
                object: Handle(1),
            },
        ),
    ];
    for (name, message) in cases {
        let mut hijacked = Hijacked::greeted().await;
        hijacked.say(&message).await;
        hijacked.say(&call(SHOP, ECHO, &[])).await;
        let ended = hijacked.end().await;
        assert_eq!(ended.outcome, Err(ScriptError::EngineFailed), "{name}");
        assert_eq!(ended.methods, [""; 0], "{name}");
    }
}

#[tokio::test]
async fn an_object_cannot_be_used_once_it_is_let_go() {
    let mut hijacked = Hijacked::greeted().await;
    hijacked.say(&call(SHOP, OPEN, &[])).await;
    let ToChild::Answer(Ok(SentReply::Object(SentObject { handle, .. }))) = hijacked.hear().await
    else {
        panic!("expected an object");
    };
    hijacked.say(&call(handle, ECHO, &[])).await;
    hijacked.say(&FromChild::Release(handle)).await;
    hijacked.say(&call(handle, ECHO, &[])).await;
    let ended = hijacked.end().await;
    assert_eq!(ended.outcome, Err(ScriptError::EngineFailed));
    assert_eq!(ended.methods, ["open", "echo"]);
}

/// Everything is sent at once, so it lies ready to be read when the first call is refused.
#[tokio::test]
async fn no_call_follows_a_refusal() {
    let mut hijacked = Hijacked::greeted().await;
    let calls: Vec<u8> = [ECHO, REFUSE, ECHO, OPEN]
        .iter()
        .flat_map(|asked| frame(&call(SHOP, *asked, &[])))
        .chain(frame(&FromChild::Finished(Ok(()))))
        .collect();
    hijacked.app.write_all(&calls).await.unwrap();
    let ended = hijacked.end().await;
    let denied = EngineError::Refused(Refusal::Denied);
    assert_eq!(ended.outcome, Err(ScriptError::StoppedByHost(denied)));
    assert_eq!(ended.methods, ["echo", "refuse"]);
}

#[tokio::test]
async fn no_call_follows_the_end() {
    let mut hijacked = Hijacked::greeted().await;
    let all = [
        frame(&FromChild::Finished(Ok(()))),
        frame(&call(SHOP, ECHO, &[])),
        frame(&FromChild::Print("more".to_owned())),
    ];
    hijacked.app.write_all(&all.concat()).await.unwrap();
    let ended = hijacked.end().await;
    assert_eq!(ended.outcome, Ok(()));
    assert_eq!(ended.methods, [""; 0]);
    assert_eq!(ended.shown, []);
}

/// A program that does not wait for its answers gets no second call at the same time.
#[tokio::test]
async fn a_call_waits_for_the_one_before() {
    let mut hijacked = Hijacked::greeted().await;
    let calls = [WAIT, ECHO].map(|asked| frame(&call(SHOP, asked, &[])));
    hijacked.app.write_all(&calls.concat()).await.unwrap();
    let waited = timeout(Duration::from_millis(200), &mut hijacked.outcome).await;
    assert!(waited.is_err());
    assert_eq!(*hijacked.asks.methods.lock().unwrap(), ["wait"]);
    hijacked.outcome.abort();
}

#[tokio::test]
async fn labels_can_only_be_parts_of_the_source() {
    #[expect(
        clippy::reversed_empty_ranges,
        reason = "what a hostile program would send"
    )]
    let outside = [0..99, 4..2, 0..6, usize::MAX..usize::MAX];
    for label in outside {
        let mut hijacked = Hijacked::greeted().await;
        let value = Value::Null;
        hijacked.say(&FromChild::Result { label, value }).await;
        let ended = hijacked.end().await;
        assert_eq!(ended.outcome, Err(ScriptError::EngineFailed));
        assert_eq!(ended.shown, []);
    }
}

#[tokio::test]
async fn an_error_is_cut_and_points_into_the_source_or_nowhere() {
    for (offset, column) in [(Some(5), Some(6)), (Some(6), None), (Some(99), None)] {
        let mut hijacked = Hijacked::greeted().await;
        let message = "x".repeat(MESSAGE_LIMIT_CHARS * 2);
        let thrown = Failure::Thrown { message, offset };
        hijacked.say(&FromChild::Finished(Err(thrown))).await;
        let Err(ScriptError::Thrown { message, position }) = hijacked.end().await.outcome else {
            panic!("expected the error of the script");
        };
        assert_eq!(message.chars().count(), MESSAGE_LIMIT_CHARS);
        assert_eq!(position.map(|position| position.column), column);
    }
}

#[tokio::test]
async fn endless_output_is_stopped() {
    let mut hijacked = Hijacked::greeted().await;
    let print = frame(&FromChild::Print("x".repeat(1 << 20)));
    let mut sent = 0;
    while hijacked.app.write_all(&print).await.is_ok() {
        sent += 1;
        assert!(sent < 100);
    }
    assert_eq!(
        hijacked.end().await.outcome,
        Err(ScriptError::TooMuchOutput)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn endless_objects_are_stopped() {
    let mut hijacked = Hijacked::greeted().await;
    for _ in 1..LIVE_OBJECT_LIMIT {
        hijacked.say(&call(SHOP, OPEN, &[])).await;
        hijacked.hear().await;
    }
    hijacked.say(&call(SHOP, OPEN, &[])).await;
    assert_eq!(hijacked.end().await.outcome, Err(ScriptError::OutOfMemory));
}

#[tokio::test]
async fn a_message_that_does_not_end_is_not_waited_for() {
    let mut hijacked = Hijacked::greeted().await;
    let print = frame(&FromChild::Print("never complete".to_owned()));
    hijacked
        .app
        .write_all(&print[..print.len() - 1])
        .await
        .unwrap();
    let ended = hijacked.end().await;
    assert_eq!(ended.outcome, Err(ScriptError::EngineFailed));
}

/// A shell script in the place of `datawicket-script`.
struct Impostor {
    folder: TempDir,
}

impl Impostor {
    fn new(commands: &str) -> Self {
        let folder = tempfile::tempdir().unwrap();
        let greeting = |build| frame(&FromChild::Hello(build));
        let wait = frame(&call(SHOP, WAIT, &[]));
        for (name, content) in [
            ("hello", greeting(BUILD)),
            ("old", greeting(BUILD.wrapping_add(1))),
            ("wait", wait),
            ("print", frame(&FromChild::Print("said".to_owned()))),
            (
                "program",
                format!("#!/bin/sh\ncd \"${{0%/*}}\"\n{commands}").into(),
            ),
        ] {
            fs::write(folder.path().join(name), content).unwrap();
        }
        let impostor = Self { folder };
        fs::set_permissions(impostor.path(), Permissions::from_mode(0o700)).unwrap();
        impostor
    }

    fn path(&self) -> PathBuf {
        self.folder.path().join("program")
    }

    async fn run(&self, time_limit: Duration) -> (Vec<ScriptEvent>, Arc<Asks>) {
        let asks = Arc::default();
        let request = ScriptRequest {
            source: SOURCE.to_owned(),
            globals: shop(&asks),
            time_limit,
            cancel: CancellationToken::new(),
        };
        let mut events = run_in(Ok(self.path()), request);
        let mut all = Vec::new();
        while let Some(event) = timeout(TEST_LIMIT, events.recv()).await.unwrap() {
            all.push(event);
        }
        (all, asks)
    }
}

fn finished(error: impl Into<ScriptError>) -> ScriptEvent {
    ScriptEvent::Finished(Err(error.into()))
}

#[tokio::test(flavor = "multi_thread")]
async fn a_program_that_does_not_greet_as_it_should_gets_no_script() {
    for (commands, reason) in [
        ("exit 0", StartError::Failed),
        ("/bin/cat print", StartError::Failed),
        ("/bin/cat old; exec /bin/sleep 20", StartError::OtherVersion),
        ("exec /bin/sleep 20", StartError::Failed),
    ] {
        let (events, _) = Impostor::new(commands).run(TEST_LIMIT).await;
        assert_eq!(events, [finished(reason)], "{commands}");
    }
}

#[tokio::test]
async fn a_program_that_cannot_start_is_told_from_one_that_is_missing() {
    let impostor = Impostor::new("");
    fs::set_permissions(impostor.path(), Permissions::from_mode(0o600)).unwrap();
    let (events, _) = impostor.run(TEST_LIMIT).await;
    assert_eq!(events, [finished(StartError::Failed)]);
    fs::remove_file(impostor.path()).unwrap();
    let (events, _) = impostor.run(TEST_LIMIT).await;
    assert_eq!(events, [finished(StartError::Missing)]);
}

/// It ignores that the app hangs up, and the signals it can ignore.
#[tokio::test(flavor = "multi_thread")]
async fn a_silent_program_is_killed_at_the_time_limit() {
    let impostor = Impostor::new(
        "trap '' HUP INT TERM PIPE
        /bin/echo $$ > id
        /bin/cat hello
        while :; do :; done",
    );
    let time_limit = Duration::from_secs(1);
    let (events, _) = impostor.run(time_limit).await;
    assert_eq!(events, [finished(ScriptError::TimedOut(time_limit))]);

    let id = fs::read_to_string(impostor.folder.path().join("id")).unwrap();
    let id = rustix::process::Pid::from_raw(id.trim().parse().unwrap()).unwrap();
    let found = rustix::process::test_kill_process(id);
    assert_eq!(found, Err(rustix::io::Errno::SRCH));
}

#[tokio::test(flavor = "multi_thread")]
async fn an_endless_message_ends_the_script() {
    let (events, _) = Impostor::new("/bin/cat hello; exec /bin/cat /dev/zero")
        .run(TEST_LIMIT)
        .await;
    assert_eq!(events, [finished(ScriptError::EngineFailed)]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_program_that_dies_during_a_call_gives_the_call_up() {
    let started = Instant::now();
    let (events, asks) = Impostor::new("/bin/cat hello print wait")
        .run(TEST_LIMIT)
        .await;
    let said = ScriptEvent::Print("said".to_owned());
    assert_eq!(events, [said, finished(ScriptError::EngineFailed)]);
    assert!(started.elapsed() < Duration::from_secs(5));
    assert_eq!(*asks.methods.lock().unwrap(), ["wait"]);
    assert_eq!(asks.abandoned.load(Ordering::SeqCst), 1);
}
