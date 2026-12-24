use std::{
    collections::BTreeSet,
    iter,
    ops::Range,
    sync::{Arc, Mutex},
    time::Duration,
};

use async_trait::async_trait;
use datawicket_core::{
    browse::{BrowseRequest, CountRequest, FilterRequest, Page},
    catalog::{CatalogObject, CompletionData, CompletionObject, ObjectDetail, ObjectRef},
    connection::{Connection, EngineId, TabId},
    edit::{PlannedEdit, RowEdit},
    engine::{
        Column, ConnectRequest, DatabaseChoice, EditRequest, Engine, EngineDescriptor, EngineError,
        IamRegion, Language, ParsedUrl, Prepared, Preview, PreviewRequest, Returned, Returns,
        RunEvent, RunHandle, RunRequest, RunSummary, ServerInfo, Session, SpecError,
    },
    operation::{Operation, Risk, Trait},
    value::Value,
};
use tokio::sync::{mpsc, watch};

#[derive(Default)]
pub struct FakeDatabase {
    /// Everything that got past the gate, and whether it was sent read only.
    pub ran: Mutex<Vec<(String, bool)>>,
    /// The one each run asked for.
    pub databases: Mutex<Vec<Option<String>>>,
    pub closed_tabs: Mutex<Vec<TabId>>,
    pub cancelled: Mutex<usize>,
    /// While it is set, no connection opens, `hold` does not end, and `linger` does not stop after
    /// it was cancelled.
    pub is_slow: watch::Sender<bool>,
    pub catalog: Mutex<Vec<CatalogObject>>,
    /// What it answers about names. An error until there is something.
    pub names: Mutex<Option<CompletionData>>,
    /// While it is set, answers about names stay on their way.
    pub holds_names: watch::Sender<bool>,
    /// What it answers about fields. An error for what is not here.
    pub samples: Mutex<Vec<CompletionObject>>,
    /// While it is set, answers about fields stay on their way.
    pub holds_samples: watch::Sender<bool>,
    /// The collections that somebody asked the fields of.
    pub sampled: Mutex<Vec<ObjectRef>>,
    pub connects: Mutex<usize>,
    /// What it knows about its objects, and the source of each one it has that of.
    pub details: Mutex<Vec<ObjectDetail>>,
    pub sources_of: Mutex<Vec<(ObjectRef, String)>>,
    /// Everything it was asked to describe.
    pub described: Mutex<Vec<ObjectRef>>,
    /// While it is set, answers about one object stay on their way.
    pub holds_details: watch::Sender<bool>,
    /// Why connecting fails. Signing in to AWS puts it right.
    pub refuses: Mutex<Option<EngineError>>,
    /// AWS profiles.
    pub signed_in_to: Mutex<Vec<String>>,
    pub passwords: Mutex<Vec<String>>,
    /// Shared by everything that is being prepared and never gets done.
    preparing: Arc<()>,
}

impl FakeDatabase {
    pub fn sources(&self) -> Vec<String> {
        let ran = self.ran.lock().unwrap();
        ran.iter().map(|(source, _)| source.clone()).collect()
    }

    async fn stop(&self, statement: &str) -> EngineError {
        if statement == "linger" {
            self.while_slow().await;
        }
        *self.cancelled.lock().unwrap() += 1;
        EngineError::Cancelled
    }

    async fn sample(&self, objects: &[ObjectRef]) -> Result<CompletionData, EngineError> {
        self.sampled.lock().unwrap().extend_from_slice(objects);
        let mut holds_samples = self.holds_samples.subscribe();
        holds_samples.wait_for(|holds| !holds).await.unwrap();
        let samples = self.samples.lock().unwrap().clone();
        let of = |object: &ObjectRef| samples.iter().find(|it| it.object == *object).cloned();
        match objects.iter().map(of).collect() {
            Some(objects) => Ok(CompletionData {
                objects,
                ..CompletionData::default()
            }),
            None => unsupported(),
        }
    }

    async fn while_slow(&self) {
        let mut is_slow = self.is_slow.subscribe();
        is_slow.wait_for(|is_slow| !is_slow).await.unwrap();
    }

    pub fn is_preparing(&self) -> bool {
        Arc::strong_count(&self.preparing) > 1
    }
}

pub struct FakeEngine {
    database: Arc<FakeDatabase>,
    descriptor: EngineDescriptor,
}

impl FakeEngine {
    pub const SCRIPTS: &str = "scripts";

    pub fn new(database: Arc<FakeDatabase>) -> Self {
        Self {
            database,
            descriptor: EngineDescriptor {
                id: EngineId("fake".to_owned()),
                name: "Fake",
                logo: "postgres",
                language: Language::Sql,
                url_schemes: &[],
                default_port: 1,
                sign_ins: &[],
                routes: &[],
                iam_region: IamRegion::Used,
                returns: Returns::Rows,
                databases: DatabaseChoice::OnePerConnection,
            },
        }
    }

    pub fn for_scripts(database: Arc<FakeDatabase>) -> Self {
        let engine = Self::new(database);
        Self {
            descriptor: EngineDescriptor {
                id: EngineId(Self::SCRIPTS.to_owned()),
                language: Language::JavaScript,
                returns: Returns::Documents,
                databases: DatabaseChoice::OnePerRun { default: "test" },
                ..engine.descriptor
            },
            ..engine
        }
    }
}

fn split(source: &str) -> Vec<Range<usize>> {
    let mut end = 0;
    source
        .split_inclusive(';')
        .map(|part| {
            let start = end + part.len() - part.trim_start().len();
            end += part.len();
            start..start + part.trim_matches([' ', '\n', ';']).len()
        })
        .filter(|range| !range.is_empty())
        .collect()
}

fn operation(source: &str) -> Operation {
    Operation {
        summary: source.to_owned(),
        source: source.to_owned(),
        risk: match source.split(' ').next() {
            Some("drop") => Risk::High,
            Some("update" | "linger" | "call") => Risk::Change,
            _ => Risk::Read,
        },
        objects: vec![],
        traits: match source.starts_with("call ") {
            true => BTreeSet::from([Trait::HiddenEffects]),
            false => BTreeSet::new(),
        },
    }
}

#[async_trait]
impl Engine for FakeEngine {
    fn descriptor(&self) -> &EngineDescriptor {
        &self.descriptor
    }

    fn parse_url(&self, _: &str) -> Result<ParsedUrl, SpecError> {
        Err(SpecError::UnknownUrl)
    }

    fn validate(&self, _: &Connection) -> Result<(), SpecError> {
        Ok(())
    }

    fn statements(&self, source: &str) -> Vec<Range<usize>> {
        match self.descriptor.returns {
            Returns::Rows => split(source),
            Returns::Documents => iter::once(0..source.len()).collect(),
        }
    }

    async fn connect(&self, _: ConnectRequest) -> Result<Arc<dyn Session>, EngineError> {
        FakeSession::open(&self.database).await
    }
}

pub struct FakeSession(Arc<FakeDatabase>);

impl FakeSession {
    pub async fn open(database: &Arc<FakeDatabase>) -> Result<Arc<dyn Session>, EngineError> {
        database.while_slow().await;
        *database.connects.lock().unwrap() += 1;
        match database.refuses.lock().unwrap().clone() {
            Some(error) => Err(error),
            None => Ok(Arc::new(Self(Arc::clone(database)))),
        }
    }
}

async fn released(holds: &watch::Sender<bool>) {
    let mut holds = holds.subscribe();
    holds.wait_for(|holds| !holds).await.unwrap();
}

fn unsupported<T>() -> Result<T, EngineError> {
    Err(EngineError::Unsupported("fake".to_owned()))
}

async fn perform(
    database: &FakeDatabase,
    request: &RunRequest,
    events: &mpsc::Sender<RunEvent>,
) -> Result<u64, EngineError> {
    let mut returned = 0;
    for (index, range) in split(&request.source).into_iter().enumerate() {
        let start = range.start;
        if let Some(said) = said_by_script(&request.source[range.clone()]) {
            for event in said {
                events.send(event).await.ok();
            }
            continue;
        }
        let operation = operation(&request.source[range]);
        if request.cancel.is_cancelled() {
            return Err(EngineError::Cancelled);
        }
        request.gate.admit(&operation).await?;
        let source = operation.source.clone();
        let sent = (source.clone(), request.read_only);
        database.ran.lock().unwrap().push(sent);
        let (mut affected, mut found) = (None, None);
        events
            .send(RunEvent::Started { index, operation })
            .await
            .unwrap();
        end_early(database, request, (&source, start)).await?;
        match source.split(' ').next() {
            Some("select") => {
                let has_limit = request.limits.rows.get() <= 1_000;
                let rows = if has_limit { 3 } else { 5_000 };
                returned += rows;
                for event in answer(rows) {
                    events.send(event).await.ok();
                }
            }
            Some("find") => found = Some(one_document()),
            Some("say") => events.send(RunEvent::Notice(source)).await.unwrap(),
            _ => affected = Some(5),
        }
        let done = RunEvent::OperationDone {
            index,
            affected,
            returned: found,
            took: Duration::from_millis(1),
        };
        events.send(done).await.ok();
    }
    Ok(returned)
}

async fn end_early(
    database: &FakeDatabase,
    request: &RunRequest,
    (source, start): (&str, usize),
) -> Result<(), EngineError> {
    match source.split(' ').next() {
        Some("fail") => Err(EngineError::Query {
            message: "no such column".to_owned(),
            code: Some("42703".to_owned()),
            position: Some(start + "fail ".len()),
        }),
        Some("hold") => {
            database.while_slow().await;
            Ok(())
        }
        Some(word @ ("wait" | "linger")) => {
            request.cancel.cancelled().await;
            Err(database.stop(word).await)
        }
        _ => Ok(()),
    }
}

/// What a script does without asking the database.
fn said_by_script(words: &str) -> Option<Vec<RunEvent>> {
    let left = |label: &str, value| {
        let label = label.to_owned();
        Some(vec![RunEvent::Result { label, value }])
    };
    let words: Vec<_> = words.split(' ').collect();
    match words[..] {
        ["print", text] => Some(vec![RunEvent::Print(text.to_owned())]),
        ["print", text, times] => {
            let print = RunEvent::Print(text.to_owned());
            Some(vec![print; times.parse().unwrap()])
        }
        ["leave", label] => left(label, Value::Int32(7)),
        ["leave", label, count] => left(label, documents(count.parse().unwrap())),
        _ => None,
    }
}

fn document(id: i32) -> Value {
    Value::Document(vec![("_id".to_owned(), Value::Int32(id))])
}

fn one_document() -> Returned {
    Returned {
        count: 1,
        values: vec![document(0)],
    }
}

fn documents(count: i32) -> Value {
    Value::Array((0..count).map(document).collect())
}

fn answer(rows: u64) -> [RunEvent; 2] {
    let columns = ["id", "name"].map(|name| Column {
        name: name.to_owned(),
        type_name: "text".to_owned(),
    });
    let rows = (0..rows)
        .map(|row| vec![Value::Text(row.to_string()), Value::Null])
        .collect();
    [RunEvent::Columns(columns.to_vec()), RunEvent::Rows(rows)]
}

#[async_trait]
impl Session for FakeSession {
    async fn server(&self) -> Result<ServerInfo, EngineError> {
        Ok(ServerInfo {
            version: "Fake 1.0".to_owned(),
            signed_in_as: Some("app_readonly".to_owned()),
        })
    }

    async fn catalog(&self) -> Result<Vec<CatalogObject>, EngineError> {
        Ok(self.0.catalog.lock().unwrap().clone())
    }

    async fn describe(&self, object: &ObjectRef) -> Result<ObjectDetail, EngineError> {
        self.0.described.lock().unwrap().push(object.clone());
        let details = self.0.details.lock().unwrap().clone();
        released(&self.0.holds_details).await;
        let detail = details.into_iter().find(|it| it.object == *object);
        detail.map_or_else(unsupported, Ok)
    }

    async fn completion_data(
        &self,
        objects: Option<&[ObjectRef]>,
    ) -> Result<CompletionData, EngineError> {
        if let Some(objects) = objects {
            return self.0.sample(objects).await;
        }
        let names = self.0.names.lock().unwrap().clone();
        released(&self.0.holds_names).await;
        names.map_or_else(unsupported, Ok)
    }

    async fn definition(&self, object: &ObjectRef) -> Result<Option<String>, EngineError> {
        let sources = self.0.sources_of.lock().unwrap().clone();
        released(&self.0.holds_details).await;
        let source = sources.into_iter().find(|(of, _)| of == object);
        Ok(source.map(|(_, source)| source))
    }

    async fn browse(&self, _: &BrowseRequest) -> Result<Page, EngineError> {
        unsupported()
    }

    fn browse_source(&self, request: &BrowseRequest) -> Result<String, EngineError> {
        Ok(format!("select * from {}", request.object.path.join(".")))
    }

    async fn count(&self, _: &CountRequest) -> Result<u64, EngineError> {
        unsupported()
    }

    fn filter_source(&self, _: &FilterRequest) -> Result<String, EngineError> {
        unsupported()
    }

    async fn prepare(&self, source: &str) -> Result<Prepared, EngineError> {
        if source.contains("slow") {
            let _preparing = Arc::clone(&self.0.preparing);
            std::future::pending::<()>().await;
        }
        let operations = split(source)
            .into_iter()
            .map(|range| operation(&source[range]))
            .collect();
        Ok(Prepared {
            operations,
            complete: true,
        })
    }

    async fn run(&self, request: RunRequest) -> Result<RunHandle, EngineError> {
        let (sender, events) = mpsc::channel(8);
        let database = Arc::clone(&self.0);
        tokio::spawn(async move {
            let asked = request.database.clone();
            database.databases.lock().unwrap().push(asked);
            let finished = perform(&database, &request, &sender)
                .await
                .map(|returned| RunSummary {
                    returned,
                    truncated: false,
                    took: Duration::from_millis(1),
                });
            sender.send(RunEvent::Finished(finished)).await.ok();
        });
        Ok(RunHandle { events })
    }

    async fn preview(&self, _: PreviewRequest) -> Result<Preview, EngineError> {
        unsupported()
    }

    fn plan_edits(&self, _: &[RowEdit]) -> Result<Vec<PlannedEdit>, EngineError> {
        unsupported()
    }

    async fn apply_edits(&self, _: EditRequest) -> Result<(), EngineError> {
        unsupported()
    }

    async fn close_tab(&self, tab: TabId) {
        self.0.closed_tabs.lock().unwrap().push(tab);
    }

    async fn close(&self) {}
}
