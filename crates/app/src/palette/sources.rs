use std::{collections::HashSet, sync::Arc};

use datawicket_core::{connection::ConnectionId, engine::Language};
use datawicket_store::{ListedRun, SavedQuery};
use datawicket_ui::IconName;
use gpui::{App, SharedString};

use super::{
    LookFor,
    ranking::{Closeness, Kind},
    search::{Detail, Item, Label, SearchedConnection, Sources, Target},
};
use crate::{
    console::{one_line, time_since},
    services::{KnownConnection, Services},
};

/// What you ran, for searching and to know which connections you used last.
#[derive(Default)]
pub struct Runs {
    items: Arc<Vec<Item>>,
    connections: Vec<ConnectionId>,
}

/// Where everything there is to find comes from.
pub struct Collected<'a> {
    pub services: &'a Services,
    pub look_for: &'a LookFor,
    pub runs: &'a Runs,
}

impl Runs {
    /// The runs are sorted newest first. Only the last one of the same text can be found.
    pub fn new(runs: &[ListedRun]) -> Self {
        let mut texts = HashSet::new();
        let items = runs.iter().filter_map(|run| {
            let name = one_line(&run.excerpt);
            texts.insert(name.clone()).then(|| run_item(run, name))
        });
        let mut used = HashSet::new();
        let connections = runs.iter().map(|run| run.connection);
        Self {
            items: Arc::new(items.collect()),
            connections: connections.filter(|id| used.insert(*id)).collect(),
        }
    }
}

fn run_item(run: &ListedRun, name: String) -> Item {
    let label = Label {
        icon: IconName::Clock.into(),
        name: name.into(),
        detail: Detail::Words(format!("ran {}", time_since(run.started_at)).into()),
    };
    Item::new(
        (Target::Run(run.id), Kind::Run),
        label,
        Some(run.connection),
    )
}

fn query_item(query: &SavedQuery) -> Item {
    let label = Label {
        icon: IconName::Bookmark.into(),
        name: SharedString::from(query.name.clone()),
        detail: Detail::Words("saved query".into()),
    };
    let target = Target::SavedQuery(query.id);
    Item::new((target, Kind::SavedQuery), label, query.connection)
}

impl Collected<'_> {
    pub fn sources(&self, cx: &App) -> Sources {
        let known = self.services.known.read(cx);
        match self.look_for {
            LookFor::Everything { tabs, current } => {
                let connections = known.tree.connections.iter();
                let queries = &self.services.queries.read(cx).all;
                let queries = queries.iter().map(|query| query_item(query));
                Sources {
                    connections: connections
                        .map(|it| SearchedConnection {
                            names: self.services.names.read(cx).of(it.id),
                            ..self.searched(it, *current)
                        })
                        .collect(),
                    items: tabs.iter().cloned().chain(queries).collect(),
                    runs: Arc::clone(&self.runs.items),
                }
            }
            LookFor::ConnectionFor(_) => Sources {
                connections: known
                    .using(Language::Sql)
                    .map(|it| self.searched(it, None))
                    .collect(),
                ..Sources::default()
            },
        }
    }

    fn searched(
        &self,
        connection: &KnownConnection,
        current: Option<ConnectionId>,
    ) -> SearchedConnection {
        let id = connection.id;
        let used = self.runs.connections.iter().position(|it| *it == id);
        SearchedConnection {
            id,
            face: connection.face.clone(),
            closeness: match (current == Some(id), used) {
                (true, _) => Closeness::Current,
                (false, Some(position)) => Closeness::Recent(position),
                (false, None) => Closeness::Rest,
            },
            names: None,
        }
    }
}
