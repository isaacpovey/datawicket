use std::{
    future::pending,
    sync::{
        Arc, Mutex,
        atomic::{AtomicI32, AtomicUsize, Ordering},
    },
    thread,
    time::Duration,
};

use async_trait::async_trait;
use datawicket_core::{
    engine::{EngineError, Refusal},
    value::Value,
};
use datawicket_js::{
    Global, HostCall, HostClass, HostError, HostObject, Method, Reply, ScriptError, ScriptEvent,
    ScriptRequest, run,
};
use tokio::{sync::mpsc::Receiver, task::block_in_place, time::timeout};
use tokio_util::sync::CancellationToken;

/// Holds when the limits under test do not.
const TEST_LIMIT: Duration = Duration::from_secs(90);

pub const TIME_LIMIT: Duration = Duration::from_secs(60);

/// The host's side of a run: what it was asked to do.
#[derive(Default)]
pub struct Shop {
    pub calls: Mutex<Vec<HostCall>>,
    /// Calls to `wait` that were dropped before they finished.
    pub abandoned: AtomicUsize,
}

impl Shop {
    pub fn arguments(&self) -> Vec<Value> {
        let calls = self.calls.lock().unwrap();
        calls
            .iter()
            .flat_map(|call| call.arguments.clone())
            .collect()
    }

    pub fn methods(&self) -> Vec<&'static str> {
        let calls = self.calls.lock().unwrap();
        calls.iter().map(|call| call.method).collect()
    }

    pub fn abandoned(&self) -> usize {
        self.abandoned.load(Ordering::SeqCst)
    }
}

const fn method(name: &'static str, parameters: &'static [&'static str]) -> Method {
    Method { name, parameters }
}

static SHOP: HostClass = HostClass {
    name: "Shop",
    methods: &[
        method("table", &["name"]),
        method("send", &["filter", "options"]),
        method("echo", &["value"]),
        method("nothing", &[]),
        method("fail", &[]),
        method("lose", &[]),
        method("remove", &["filter"]),
        method("wait", &[]),
        method("block", &[]),
        method("integer", &["digits"]),
        method("deep", &["levels"]),
        method("broken", &[]),
        method("stream", &["parts"]),
    ],
    member: Some("table"),
    next_item: None,
    result: None,
};

static TABLE: HostClass = HostClass {
    name: "Table",
    methods: &[
        method("find", &["filter"]),
        method("remove", &["filter"]),
        method("name", &[]),
    ],
    member: None,
    next_item: None,
    result: None,
};

static ROWS: HostClass = HostClass {
    name: "Rows",
    methods: &[method("toArray", &[]), method("next", &[])],
    member: None,
    next_item: Some("next"),
    result: Some("toArray"),
};

pub struct ShopObject(pub Arc<Shop>);

struct Abandoned<'a>(&'a AtomicUsize);

impl Drop for Abandoned<'_> {
    fn drop(&mut self) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}

#[async_trait]
impl HostObject for ShopObject {
    fn class(&self) -> &'static HostClass {
        &SHOP
    }

    async fn call(&self, call: HostCall) -> Result<Reply, HostError> {
        self.0.calls.lock().unwrap().push(call.clone());
        match (call.method, call.arguments.as_slice()) {
            ("block", _) => {
                block_in_place(|| thread::sleep(Duration::from_secs(3)));
                Ok(Reply::Undefined)
            }
            ("table", [Value::Text(name)]) => Ok(Reply::Object(Arc::new(Table {
                shop: Arc::clone(&self.0),
                name: name.clone(),
            }))),
            ("echo", [value]) => Ok(Reply::Value(value.clone())),
            ("integer", [Value::Text(digits)]) => {
                Ok(Reply::Value(Value::Int64(digits.parse().unwrap())))
            }
            ("deep", [Value::Int32(levels)]) => Ok(Reply::Object(Arc::new(Deep(*levels)))),
            ("stream", [Value::Int32(parts)]) => Ok(Reply::Object(Arc::new(Stream {
                shop: Arc::clone(&self.0),
                left: AtomicI32::new(*parts),
            }))),
            ("broken", _) => Ok(Reply::Object(Arc::new(Broken))),
            ("fail", _) => Err(HostError::Throw("the shop is shut".to_owned())),
            ("lose", _) => Err(HostError::Stop(EngineError::Lost)),
            ("remove", _) => Err(refused()),
            ("wait", _) => {
                let _abandoned = Abandoned(&self.0.abandoned);
                pending().await
            }
            _ => Ok(Reply::Undefined),
        }
    }
}

pub fn refused() -> HostError {
    HostError::Stop(EngineError::Refused(Refusal::Denied))
}

struct Table {
    shop: Arc<Shop>,
    name: String,
}

#[async_trait]
impl HostObject for Table {
    fn class(&self) -> &'static HostClass {
        &TABLE
    }

    async fn call(&self, call: HostCall) -> Result<Reply, HostError> {
        self.shop.calls.lock().unwrap().push(call.clone());
        match call.method {
            "find" => Ok(Reply::Object(Arc::new(Rows {
                shop: Arc::clone(&self.shop),
                read: AtomicUsize::new(0),
            }))),
            "remove" => Err(refused()),
            _ => Ok(Reply::Value(Value::Text(self.name.clone()))),
        }
    }
}

static DEEP: HostClass = HostClass {
    name: "Deep",
    methods: &[],
    member: None,
    next_item: None,
    result: Some("value"),
};

/// Gives arrays inside each other as its result.
struct Deep(i32);

#[async_trait]
impl HostObject for Deep {
    fn class(&self) -> &'static HostClass {
        &DEEP
    }

    async fn call(&self, _call: HostCall) -> Result<Reply, HostError> {
        Ok(Reply::Value(nested(self.0)))
    }
}

static STREAM: HostClass = HostClass {
    name: "Stream",
    methods: &[],
    member: None,
    next_item: None,
    result: Some("part"),
};

/// Gives its result in parts of 8 MiB, each with one item.
struct Stream {
    shop: Arc<Shop>,
    left: AtomicI32,
}

#[async_trait]
impl HostObject for Stream {
    fn class(&self) -> &'static HostClass {
        &STREAM
    }

    async fn call(&self, call: HostCall) -> Result<Reply, HostError> {
        self.shop.calls.lock().unwrap().push(call);
        Ok(match self.left.fetch_sub(1, Ordering::SeqCst) {
            1.. => Reply::Part(vec![Value::Text("x".repeat(8 * 1024 * 1024))]),
            _ => Reply::Undefined,
        })
    }
}

static BROKEN: HostClass = HostClass {
    name: "Broken",
    methods: &[],
    member: None,
    next_item: None,
    result: Some("value"),
};

/// Fails when its result is asked for.
struct Broken;

#[async_trait]
impl HostObject for Broken {
    fn class(&self) -> &'static HostClass {
        &BROKEN
    }

    async fn call(&self, _call: HostCall) -> Result<Reply, HostError> {
        Err(HostError::Throw("the rows are gone".to_owned()))
    }
}

pub fn nested(levels: i32) -> Value {
    (1..levels).fold(Value::Array(Vec::new()), |inner, _| {
        Value::Array(vec![inner])
    })
}

/// Three rows, `{ _id: 1 }` to `{ _id: 3 }`.
struct Rows {
    shop: Arc<Shop>,
    read: AtomicUsize,
}

pub fn row(id: i32) -> Value {
    Value::Document(vec![("_id".to_owned(), Value::Int32(id))])
}

#[async_trait]
impl HostObject for Rows {
    fn class(&self) -> &'static HostClass {
        &ROWS
    }

    async fn call(&self, call: HostCall) -> Result<Reply, HostError> {
        self.shop.calls.lock().unwrap().push(call.clone());
        if call.method == "toArray" {
            return Ok(Reply::Value(Value::Array((1..=3).map(row).collect())));
        }
        Ok(match self.read.fetch_add(1, Ordering::SeqCst) {
            read @ 0..3 => Reply::Value(row(i32::try_from(read).unwrap() + 1)),
            _ => Reply::Undefined,
        })
    }
}

#[derive(Debug, PartialEq)]
pub struct Ended {
    pub prints: Vec<String>,
    pub results: Vec<(String, Value)>,
    pub outcome: Result<(), ScriptError>,
}

impl Ended {
    pub fn labels(&self) -> Vec<&str> {
        self.results
            .iter()
            .map(|(label, _)| label.as_str())
            .collect()
    }

    pub fn values(&self) -> Vec<&Value> {
        self.results.iter().map(|(_, value)| value).collect()
    }
}

pub fn request(source: &str, shop: &Arc<Shop>) -> ScriptRequest {
    let object: Arc<dyn HostObject> = Arc::new(ShopObject(Arc::clone(shop)));
    ScriptRequest {
        source: source.to_owned(),
        globals: vec![Global::Object {
            name: "shop",
            object,
        }],
        time_limit: TIME_LIMIT,
        cancel: CancellationToken::new(),
    }
}

pub async fn next(events: &mut Receiver<ScriptEvent>) -> Option<ScriptEvent> {
    timeout(TEST_LIMIT, events.recv()).await.unwrap()
}

pub async fn collect(mut events: Receiver<ScriptEvent>) -> Ended {
    let (mut prints, mut results, mut outcome) = (Vec::new(), Vec::new(), None);
    while let Some(event) = next(&mut events).await {
        assert_eq!(outcome, None, "nothing may follow the last event");
        match event {
            ScriptEvent::Print(text) => prints.push(text),
            ScriptEvent::Result { label, value } => results.push((label, value)),
            ScriptEvent::MoreItems(more) => {
                let Some((_, Value::Array(items))) = results.last_mut() else {
                    panic!("there is no list to add to");
                };
                items.extend(more);
            }
            ScriptEvent::Finished(result) => outcome = Some(result),
        }
    }
    Ended {
        prints,
        results,
        outcome: outcome.expect("the last event is missing"),
    }
}

pub async fn run_with(source: &str, shop: &Arc<Shop>) -> Ended {
    collect(run(request(source, shop))).await
}

pub async fn run_script(source: &str) -> Ended {
    run_with(source, &Arc::default()).await
}

/// The prints of a script that must succeed.
pub async fn prints(source: &str) -> Vec<String> {
    let ended = run_script(source).await;
    assert_eq!(ended.outcome, Ok(()), "{source}");
    ended.prints
}

pub fn text(text: &str) -> Value {
    Value::Text(text.to_owned())
}

pub fn document(fields: &[(&str, Value)]) -> Value {
    let fields = fields.iter();
    Value::Document(
        fields
            .map(|(key, value)| ((*key).to_owned(), value.clone()))
            .collect(),
    )
}

/// How a result shows something that is not data.
pub fn named(what: &str) -> Value {
    Value::Tagged {
        type_name: what.to_owned(),
        text: what.to_owned(),
    }
}
