use std::{collections::HashMap, sync::Arc};

use datawicket_core::{
    catalog::{CompletionData, ObjectRef},
    connection::ConnectionId,
    engine::Language,
};
use datawicket_runtime::{ConnectionError, ConnectionSettings, ConnectionState, Connections};
use datawicket_store::{History, StoreError};
use gpui::{App, AppContext, Context, Entity, EventEmitter, Subscription, Task, WeakEntity};
use thiserror::Error;
use tokio::{sync::Semaphore, task::JoinError};

use super::{
    details::{Detail, Details},
    known::{Known, count_uses},
    mongo::Shape,
    rank::Usage,
    samples::Samples,
    sql::TableDetail,
};
use crate::{
    bridge::Bridge,
    palette::{FetchedNames, KnownNames, NotFetched},
    sidebar::person,
};

/// How many samples a server takes at the same time.
const AT_ONCE: usize = 4;

/// What suggestions are made from.
#[derive(Clone)]
pub struct Suggesting {
    pub known: Entity<KnownNames>,
    pub connections: Connections,
    pub history: History,
    pub bridge: Bridge,
}

/// What can be suggested on each connection, and in each chosen schema, that a tab is on.
pub struct SuggestedNames {
    sources: Suggesting,
    /// They are gone with the last tab on their connection.
    open: HashMap<(ConnectionId, Option<String>), WeakEntity<Names>>,
}

/// What can be suggested on one connection. Shared by the tabs on it that chose the same schema.
pub struct Names {
    connection: ConnectionSettings,
    language: Language,
    /// The only one whose tables need no schema, once somebody chose it.
    schema: Option<String>,
    /// As the server gave them, for the tabs that choose another schema.
    found: Option<Arc<CompletionData>>,
    sources: Suggesting,
    pub known: Known,
    pub usage: Arc<Usage>,
    pub problem: Option<NamesError>,
    details: Details,
    samples: Samples,
    sampling: Arc<Semaphore>,
    _reading_catalog: Task<()>,
    _reading_usage: Task<()>,
    _fetched: Subscription,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stale {
    /// Something ran.
    Usage,
    /// Something ran that may have changed the schema.
    Everything,
}

#[derive(Debug, Error)]
pub enum NamesError {
    #[error("The names to suggest could not be loaded: {0}")]
    NotFetched(#[from] NotFetched),
    #[error("Your history could not be read for suggestions: {0}")]
    History(#[from] StoreError),
    #[error("Loading the names to suggest stopped: {0}")]
    Stopped(#[from] JoinError),
}

/// Other names can be suggested now.
pub struct CatalogChanged;

impl EventEmitter<CatalogChanged> for Names {}

/// The fields in this collection can be suggested now.
pub struct SampleTaken(pub ObjectRef);

impl EventEmitter<SampleTaken> for Names {}

impl SuggestedNames {
    pub fn new(sources: Suggesting) -> Self {
        Self {
            sources,
            open: HashMap::new(),
        }
    }

    pub fn on(
        &mut self,
        (connection, language, schema): (&ConnectionSettings, Language, Option<String>),
        cx: &mut Context<Self>,
    ) -> Entity<Names> {
        let place = (connection.writer.id, schema);
        let open = self.open.get(&place).and_then(WeakEntity::upgrade);
        if let Some(names) = open
            && names.read(cx).connection.is_same_place(connection)
        {
            return names;
        }
        let found = self.found_on(connection, cx);
        let on = (connection.clone(), language, place.1.clone());
        let names = cx.new(|cx| Names::new((on, found), self.sources.clone(), cx));
        self.open.insert(place, names.downgrade());
        names
    }

    /// For another schema, which only changes how the same names are written.
    fn found_on(&self, connection: &ConnectionSettings, cx: &App) -> Option<Arc<CompletionData>> {
        let open = self.open.values().filter_map(WeakEntity::upgrade);
        let mut same = open.filter(|it| it.read(cx).connection.is_same_place(connection));
        same.find_map(|names| names.read(cx).found.clone())
    }
}

impl Names {
    /// Never opens the connection, because typing should not make anybody sign in.
    fn new(
        ((connection, language, schema), found): (
            (ConnectionSettings, Language, Option<String>),
            Option<Arc<CompletionData>>,
        ),
        sources: Suggesting,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut names = Self {
            known: Known::new(CompletionData::default(), language),
            language,
            schema,
            found: None,
            usage: Arc::default(),
            problem: None,
            details: Details::default(),
            samples: Samples::default(),
            sampling: Arc::new(Semaphore::new(AT_ONCE)),
            _reading_catalog: Task::ready(()),
            _reading_usage: Task::ready(()),
            _fetched: cx.subscribe(&sources.known, |names, _, fetched, cx| {
                names.follow(fetched, cx);
            }),
            connection,
            sources,
        };
        match found {
            Some(found) => names.read(found, cx),
            None if names.is_open() => {
                let known = names.sources.known.read(cx);
                known.fetch_again(names.connection.writer.id);
            }
            // They come once it opens.
            None => {}
        }
        names.refresh(Stale::Usage, cx);
        names
    }

    fn is_open(&self) -> bool {
        let state = self
            .sources
            .connections
            .state(person(self.connection.writer.id));
        matches!(*state.borrow(), ConnectionState::Open)
    }

    fn follow(&mut self, fetched: &FetchedNames, cx: &mut Context<Self>) {
        if fetched.connection != self.connection.writer.id {
            return;
        }
        match &fetched.names {
            Ok(found) => self.read(Arc::clone(found), cx),
            Err(error) => self.fail(error.clone().into(), cx),
        }
    }

    fn read(&mut self, found: Arc<CompletionData>, cx: &Context<Self>) {
        self.found = Some(Arc::clone(&found));
        let (language, schema) = (self.language, self.schema.clone());
        let building = async move {
            let mut found = Arc::unwrap_or_clone(found);
            if let Some(schema) = schema {
                found.search_path = vec![schema];
            }
            Known::new(found, language)
        };
        let building = self.sources.bridge.run(building);
        self._reading_catalog = cx.spawn(async move |names, cx| {
            let built = building.await;
            let taken = names.update(cx, |names, cx| match built {
                Ok(known) => names.take_names(known, cx),
                Err(error) => names.fail(error.into(), cx),
            });
            // The last tab on the connection was closed.
            taken.unwrap_or(());
        });
    }

    fn take_names(&mut self, known: Known, cx: &mut Context<Self>) {
        self.known = known;
        self.details.clear();
        self.samples.clear();
        self.problem = None;
        cx.emit(CatalogChanged);
        cx.notify();
    }

    fn fail(&mut self, problem: NamesError, cx: &mut Context<Self>) {
        self.problem = Some(problem);
        cx.notify();
    }

    /// Call it after every run, and after a change to the schema from elsewhere.
    pub fn refresh(&mut self, stale: Stale, cx: &mut Context<Self>) {
        if stale == Stale::Everything {
            let id = self.connection.writer.id;
            self.sources
                .known
                .update(cx, |known, cx| known.schema_changed(id, cx));
        }
        let history = self.sources.history.clone();
        let reading = load_usage(history, (self.connection.writer.id, self.language));
        let reading = self.sources.bridge.run(reading);
        self._reading_usage = cx.spawn(async move |names, cx| {
            let usage = reading.await;
            let taken = names.update(cx, |names, cx| match usage {
                Ok(Ok(usage)) => names.usage = Arc::new(usage),
                Ok(Err(error)) => names.fail(error.into(), cx),
                Err(error) => names.fail(error.into(), cx),
            });
            // The last tab on the connection was closed.
            taken.unwrap_or(());
        });
    }

    /// Asks for the fields in these collections, unless the connection is closed or somebody asked
    /// already. [`SampleTaken`] says when one is here.
    pub fn take_samples(&mut self, wanted: Vec<ObjectRef>, cx: &Context<Self>) {
        if !self.is_open() {
            return;
        }
        for object in wanted {
            if self.samples.lacks(&object) {
                let work = self.take_sample(object.clone(), cx);
                let now = cx.background_executor().now();
                self.samples.ask(object, (now, work));
            }
        }
    }

    fn take_sample(&self, object: ObjectRef, cx: &Context<Self>) -> Task<()> {
        let sources = (self.sources.connections.clone(), Arc::clone(&self.sampling));
        let sample = load_sample(sources, (self.connection.writer.id, object.clone()));
        let sample = self.sources.bridge.run(sample);
        cx.spawn(async move |names, cx| {
            let sample = sample.await;
            let taken = names.update(cx, |names, cx| match sample {
                Ok(Ok(Sample::Taken(shape))) => names.add_sample((object, shape), cx),
                Ok(Ok(Sample::ConnectionClosed)) => names.samples.forget(&object),
                // Nobody asked for it, and the suggestions do without.
                Ok(Err(_)) | Err(_) => {}
            });
            // The last tab on the connection was closed.
            taken.unwrap_or(());
        })
    }

    fn add_sample(
        &mut self,
        (object, shape): (ObjectRef, Option<Arc<Shape>>),
        cx: &mut Context<Self>,
    ) {
        if let Known::Script { samples, .. } = &mut self.known {
            Arc::make_mut(samples).insert(object.clone(), shape);
            cx.emit(SampleTaken(object));
        }
    }

    /// What there is to suggest from, without samples that are too old.
    pub fn up_to_date(&mut self, cx: &Context<Self>) -> Known {
        let old = self.samples.expire(cx.background_executor().now());
        if let Known::Script { samples, .. } = &mut self.known
            && !old.is_empty()
        {
            Arc::make_mut(samples).retain(|object, _| !old.contains(object));
        }
        self.known.clone()
    }

    pub fn detail(&self, object: &ObjectRef) -> Option<&Detail> {
        self.details.get(object)
    }

    /// Asks the server the first time, unless the connection is closed.
    pub fn load_detail(&mut self, object: &ObjectRef, cx: &Context<Self>) {
        if self.details.renew(object) || !self.is_open() {
            return;
        }
        let connections = self.sources.connections.clone();
        let asked = (self.connection.writer.id, object.clone());
        let describe = self.sources.bridge.run(load_detail(connections, asked));
        let described = object.clone();
        let loading = cx.spawn(async move |names, cx| {
            let detail = match describe.await {
                Ok(Ok(Some(detail))) => Some(Detail::Known(detail)),
                Ok(Ok(None)) => None,
                Ok(Err(_)) | Err(_) => Some(Detail::Failed),
            };
            let taken = names.update(cx, |names, cx| {
                names.details.finish(&described, detail);
                cx.notify();
            });
            // The last tab on the connection was closed.
            taken.unwrap_or(());
        });
        self.details
            .insert(object.clone(), Detail::Loading { _work: loading });
    }
}

/// `None` when the connection was closed in the meantime.
async fn load_detail(
    connections: Connections,
    (connection, object): (ConnectionId, ObjectRef),
) -> Result<Option<TableDetail>, ConnectionError> {
    let Some(session) = connections.already_open(person(connection)).await? else {
        return Ok(None);
    };
    let detail = session.describe(&object).await?;
    Ok(Some(TableDetail::new(detail)))
}

enum Sample {
    /// Without a shape when the collection is empty, or this user may not read it.
    Taken(Option<Arc<Shape>>),
    ConnectionClosed,
}

async fn load_sample(
    (connections, sampling): (Connections, Arc<Semaphore>),
    (connection, object): (ConnectionId, ObjectRef),
) -> Result<Sample, ConnectionError> {
    // Fails only when it is closed, which it never is.
    let _sampling = sampling.acquire().await;
    let Some(session) = connections.already_open(person(connection)).await? else {
        return Ok(Sample::ConnectionClosed);
    };
    let found = session.completion_data(Some(&[object])).await?;
    let shape = found.objects.first().and_then(Shape::of);
    Ok(Sample::Taken(shape.map(Arc::new)))
}

async fn load_usage(
    history: History,
    (connection, language): (ConnectionId, Language),
) -> Result<Usage, StoreError> {
    let mut usage = Usage::default();
    for source in &history.load_recent_sources(connection).await? {
        count_uses(source, (language, &mut usage));
    }
    Ok(usage)
}

#[cfg(test)]
mod tests {
    use datawicket_core::connection::Environment;
    use gpui::TestAppContext;

    use super::*;
    use crate::{complete::sql::tests::shop, test_world::World};

    #[gpui::test]
    fn a_lookup_does_not_open_a_closed_connection(cx: &mut TestAppContext) {
        let world = World::new(&[Environment::Development]);
        let connections = world.services(cx).connections;
        let shop = world.connections[0].id;
        world.block_on(connections.open(person(shop))).unwrap();
        // It starts once somebody waits for it.
        let lookup = load_detail(connections.clone(), (shop, shop::table("public.orders")));
        connections.close(person(shop));
        assert!(world.block_on(lookup).unwrap().is_none());
        assert_eq!(*world.database.connects.lock().unwrap(), 1);
    }
}
