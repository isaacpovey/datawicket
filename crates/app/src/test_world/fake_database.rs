use std::{
    collections::BTreeSet,
    ops::Range,
    sync::{Arc, Mutex},
    time::Duration,
};

use async_trait::async_trait;
use datawicket_core::{
    browse::{BrowseRequest, Page},
    catalog::{CatalogObject, CompletionData, Index, ObjectDetail, ObjectRef},
    connection::{Connection, EngineId, TabId},
    edit::{PlannedEdit, RowEdit},
    engine::{
        Column, ConnectRequest, EditRequest, Engine, EngineDescriptor, EngineError, IamRegion,
        Language, ParsedUrl, Prepared, Preview, PreviewRequest, RunEvent, RunHandle, RunRequest,
        RunSummary, ServerInfo, Session, SpecError,
    },
    operation::{Operation, Risk, Trait},
    value::Value,
};
use tokio::sync::{mpsc, watch};

#[derive(Default)]
pub struct FakeDatabase {
    /// Everything that got past the gate, and whether it was sent read only.
    pub ran: Mutex<Vec<(String, bool)>>,
    pub closed_tabs: Mutex<Vec<TabId>>,
    pub cancelled: Mutex<usize>,
    /// While it is set, no connection opens, and `linger` does not stop after it was cancelled.
    pub is_slow: watch::Sender<bool>,
    pub catalog: Mutex<Vec<CatalogObject>>,
    /// What it answers about names. An error until there is something.
    pub names: Mutex<Option<CompletionData>>,
    /// While it is set, answers about names stay on their way.
    pub holds_names: watch::Sender<bool>,
    pub connects: Mutex<usize>,
    pub described: Mutex<Vec<ObjectRef>>,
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
            },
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
        split(source)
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
        let operation = operation(&request.source[range]);
        if request.cancel.is_cancelled() {
            return Err(EngineError::Cancelled);
        }
        request.gate.admit(&operation).await?;
        let source = operation.source.clone();
        let sent = (source.clone(), request.read_only);
        database.ran.lock().unwrap().push(sent);
        let mut affected = None;
        events
            .send(RunEvent::Started { index, operation })
            .await
            .unwrap();
        match source.split(' ').next() {
            Some("select") => {
                let has_limit = request.limits.rows.get() <= 1_000;
                let rows = if has_limit { 3 } else { 5_000 };
                returned += rows;
                for event in answer(rows) {
                    events.send(event).await.ok();
                }
            }
            Some("say") => events.send(RunEvent::Notice(source)).await.unwrap(),
            Some("fail") => {
                return Err(EngineError::Query {
                    message: "no such column".to_owned(),
                    code: Some("42703".to_owned()),
                    position: Some(start + "fail ".len()),
                });
            }
            Some(word @ ("wait" | "linger")) => {
                request.cancel.cancelled().await;
                return Err(database.stop(word).await);
            }
            _ => affected = Some(5),
        }
        let done = RunEvent::OperationDone {
            index,
            affected,
            returned: None,
            took: Duration::from_millis(1),
        };
        events.send(done).await.ok();
    }
    Ok(returned)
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
        let name = "orders_status_placed_idx";
        Ok(ObjectDetail {
            object: object.clone(),
            comment: None,
            fields: vec![],
            indexes: vec![Index {
                name: name.to_owned(),
                definition: format!("CREATE INDEX {name} ON orders USING btree (status)"),
                unique: false,
                size_bytes: None,
                scans: None,
            }],
            relations: vec![],
            constraints: vec![],
            sampled_documents: None,
        })
    }

    async fn completion_data(
        &self,
        _: Option<&[ObjectRef]>,
    ) -> Result<CompletionData, EngineError> {
        let names = self.0.names.lock().unwrap().clone();
        let mut holds_names = self.0.holds_names.subscribe();
        holds_names.wait_for(|holds| !holds).await.unwrap();
        names.map_or_else(unsupported, Ok)
    }

    async fn definition(&self, _: &ObjectRef) -> Result<Option<String>, EngineError> {
        unsupported()
    }

    async fn browse(&self, _: &BrowseRequest) -> Result<Page, EngineError> {
        unsupported()
    }

    fn browse_source(&self, request: &BrowseRequest) -> Result<String, EngineError> {
        Ok(format!("select * from {}", request.object.path.join(".")))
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
