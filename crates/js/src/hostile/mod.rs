//! Plays a script that took over its program: it can say anything to the app. The public
//! interface has no way to do that.

mod messages;
mod programs;
#[cfg(target_os = "macos")]
mod sandbox;

use std::{
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use async_trait::async_trait;
use datawicket_core::{engine::Refusal, value::Value};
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
    error::ScriptError,
    host::{Global, HostCall, HostClass, HostError, HostObject, Method, Reply},
    limits::BUILD,
    program::{InstalledProgram, SandboxNeed},
    run::{ScriptEvent, ScriptRequest, run_in},
    wire::{
        Asked, FromChild, Handle, LENGTH_BYTES, Question, Room, Sandbox, ToChild, decode, frame,
    },
};

const SOURCE: &str = "shop.echo('é')";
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
/// Of the object that `open` gives.
static OPENED_CLASS: HostClass = HostClass {
    result: Some("rows"),
    ..CLASS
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

struct Shop {
    asks: Arc<Asks>,
    class: &'static HostClass,
}

struct Abandoned<'a>(&'a AtomicUsize);

impl Drop for Abandoned<'_> {
    fn drop(&mut self) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}

#[async_trait]
impl HostObject for Shop {
    fn class(&self) -> &'static HostClass {
        self.class
    }

    async fn call(&self, call: HostCall) -> Result<Reply, HostError> {
        self.asks.methods.lock().unwrap().push(call.method);
        match call.method {
            "refuse" => Err(HostError::Stop(Refusal::Denied.into())),
            "open" => Ok(Reply::Object(Arc::new(Self {
                asks: Arc::clone(&self.asks),
                class: &OPENED_CLASS,
            }))),
            "wait" => {
                let _abandoned = Abandoned(&self.asks.abandoned);
                std::future::pending().await
            }
            _ => Ok(Reply::Undefined),
        }
    }
}

fn shop(asks: &Arc<Asks>) -> Vec<Global> {
    vec![Global::Object {
        name: "shop",
        object: Arc::new(Shop {
            asks: Arc::clone(asks),
            class: &CLASS,
        }),
    }]
}

struct Hijacked {
    app: UnixStream,
    asks: Arc<Asks>,
    events: Receiver<ScriptEvent>,
    outcome: JoinHandle<Result<(), ScriptError>>,
}

impl Hijacked {
    async fn greeted() -> Self {
        let (app, script) = UnixStream::pair().unwrap();
        let asks = Arc::<Asks>::default();
        let globals = shop(&asks);
        let (sender, events) = mpsc::channel(1024);
        let outcome = tokio::spawn(async move {
            let mut conversation = Conversation::over(script, SOURCE, &sender);
            let start_by = Instant::now() + TEST_LIMIT;
            conversation
                .expect_greeting(SandboxNeed::Optional, start_by)
                .await?;
            conversation.hold(globals).await
        });
        let mut hijacked = Self {
            app,
            asks,
            events,
            outcome,
        };
        hijacked.say(&greeting(BUILD)).await;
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

fn greeting(build: &str) -> FromChild {
    FromChild::Hello {
        build: build.to_owned(),
        sandbox: Sandbox::Off,
    }
}

/// Takes the place of `datawicket-script`.
struct TestProgram {
    folder: TempDir,
    sandbox: SandboxNeed,
}

impl TestProgram {
    fn path(&self) -> PathBuf {
        self.folder.path().join("program")
    }

    async fn run(&self, time_limit: Duration) -> (Vec<ScriptEvent>, Arc<Asks>) {
        let program = InstalledProgram {
            path: self.path(),
            sandbox: self.sandbox,
        };
        let asks = Arc::default();
        let request = ScriptRequest {
            source: SOURCE.to_owned(),
            globals: shop(&asks),
            time_limit,
            cancel: CancellationToken::new(),
        };
        let mut events = run_in(Ok(program), request);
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
