use std::{collections::BTreeMap, ops::Range, sync::Arc};

use datawicket_core::{
    catalog::ObjectRef,
    connection::{ConnectionId, Environment, TabId},
};
use datawicket_store::{HistoryId, SavedQueryId};
use datawicket_ui::{ConnectionFace, EnvironmentTag, Icon, IconName};
use gpui::SharedString;

use super::{
    names::{NameOf, Names},
    ranking::{AlsoIn, Candidate, Closeness, Fit, Kind, Rank, Wanted, fit, folded, matched},
};

/// More than anybody scrolls through. Typing another letter is faster.
const MOST_RESULTS: usize = 100;

/// Everything there is to find.
#[derive(Default)]
pub struct Sources {
    pub connections: Vec<SearchedConnection>,
    /// Tabs and saved queries.
    pub items: Vec<Item>,
    /// Newest first. Kept apart, because there can be thousands and they stay the same.
    pub runs: Arc<Vec<Item>>,
}

pub struct SearchedConnection {
    pub id: ConnectionId,
    pub face: ConnectionFace,
    pub closeness: Closeness,
    /// `None` until it was opened for the first time.
    pub names: Option<Arc<Names>>,
}

/// A tab, a saved query or a run.
#[derive(Clone)]
pub struct Item {
    target: Target,
    kind: Kind,
    label: Label,
    folded: String,
    connection: Option<ConnectionId>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Label {
    pub icon: Icon,
    pub name: SharedString,
    pub detail: Detail,
}

/// Something to open, and how.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenFound {
    pub target: Target,
    pub open_as: OpenAs,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenAs {
    /// What Return does.
    Usual,
    /// In a new console on the same connection.
    Console,
    /// What it is made of.
    Structure,
}

/// What a result opens.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    Connection(ConnectionId),
    /// A table, view, collection or function.
    Object(ConnectionId, ObjectRef),
    Tab(TabId),
    SavedQuery(SavedQueryId),
    Run(HistoryId),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Found {
    pub target: Target,
    /// When it is a column of the target.
    pub column: Option<SharedString>,
    pub label: Label,
    /// The parts of the name that were typed.
    pub matched: Vec<Range<usize>>,
}

/// What tells results with the same name apart.
#[derive(Debug, Clone, PartialEq)]
pub struct Detail {
    pub words: Option<SharedString>,
    /// Of the connection it is on.
    pub environment: Option<Environment>,
}

impl Detail {
    pub fn words(words: impl Into<SharedString>) -> Self {
        Self {
            words: Some(words.into()),
            environment: None,
        }
    }
}

/// A result before there is anything to show it with.
#[derive(Clone, Copy)]
enum Place<'a> {
    Connection(&'a SearchedConnection),
    Name(&'a SearchedConnection, &'a Names, usize),
    /// Its connection may be gone.
    Item(&'a Item, Option<&'a SearchedConnection>),
}

/// Where it goes, then its connection and its place there, so that equals never trade places.
type Ranked<'a> = ((Rank, usize, usize), Place<'a>);

/// The best results, best first. With nothing typed, the open tabs and the connections.
pub fn search(sources: &Sources, typed: &str) -> Vec<Found> {
    let typed = folded(typed);
    let words: Vec<_> = typed.split_whitespace().collect();
    if words.is_empty() {
        return without_words(sources);
    }
    let connections: BTreeMap<_, _> = sources
        .connections
        .iter()
        .enumerate()
        .map(|(at, it)| (it.id, (at, it, it.wanted(&words))))
        .collect();
    let only_here = only_here(&words);
    let items = sources.items.iter().chain(sources.runs.iter());
    let items = items.enumerate().filter_map(|(at, item)| {
        let on = item.connection.and_then(|id| connections.get(&id));
        let (closeness, wanted) = match (item.connection, on) {
            (None, _) => (Closeness::Current, &only_here),
            (Some(_), Some((_, connection, wanted))) => (connection.closeness, wanted),
            (Some(_), None) => (Closeness::Rest, &only_here),
        };
        let rank = item.rank(wanted, closeness)?;
        let on = on.map(|(_, connection, _)| *connection);
        Some(((rank, 0, at), Place::Item(item, on)))
    });
    let mut places: Vec<_> = connections
        .values()
        .flat_map(|(at, connection, wanted)| connection.places((*at, wanted)))
        .chain(items)
        .collect();
    keep_first(&mut places, |(order, _)| *order);
    places
        .into_iter()
        .map(|(_, place)| place.found(&only_here))
        .collect()
}

fn without_words(sources: &Sources) -> Vec<Found> {
    let tabs = sources.items.iter().filter(|it| it.kind == Kind::Tab);
    let tabs = tabs.map(|tab| {
        let mut connections = sources.connections.iter();
        let on = connections.find(|it| Some(it.id) == tab.connection);
        Place::Item(tab, on)
    });
    let mut connections: Vec<_> = sources.connections.iter().collect();
    connections.sort_by_key(|it| it.closeness);
    tabs.chain(connections.into_iter().map(Place::Connection))
        .take(MOST_RESULTS)
        .map(|place| place.found(&[]))
        .collect()
}

fn only_here<'a>(words: &[&'a str]) -> Vec<Wanted<'a>> {
    words
        .iter()
        .map(|word| Wanted {
            word,
            also_in: AlsoIn::Nowhere,
        })
        .collect()
}

/// Sorts the ones that are shown and drops the others.
fn keep_first<T, K: Ord>(all: &mut Vec<T>, mut order: impl FnMut(&T) -> K) {
    if all.len() > MOST_RESULTS {
        all.select_nth_unstable_by_key(MOST_RESULTS, &mut order);
        all.truncate(MOST_RESULTS);
    }
    all.sort_unstable_by_key(order);
}

impl SearchedConnection {
    fn wanted<'a>(&self, words: &[&'a str]) -> Vec<Wanted<'a>> {
        let environment = EnvironmentTag(self.face.environment).word();
        let about = folded(&format!("{} {environment}", self.face.name));
        let also_in = |word: &&str| match about.contains(*word) {
            true => AlsoIn::ConnectionName,
            false => AlsoIn::Nowhere,
        };
        words
            .iter()
            .map(|word| Wanted {
                word,
                also_in: also_in(word),
            })
            .collect()
    }

    fn places(&self, (at, wanted): (usize, &[Wanted<'_>])) -> Vec<Ranked<'_>> {
        let rank = |(fit, kind, length)| Rank {
            fit,
            closeness: self.closeness,
            kind,
            length,
        };
        let name = folded(&self.face.name);
        let whole = Candidate {
            folded: &name,
            name: 0,
        };
        let is_about_this = wanted.iter().all(|it| it.also_in == AlsoIn::ConnectionName);
        let this = fit(wanted, whole)
            .or(is_about_this.then_some(Fit::Around))
            .map(|fit| {
                let rank = rank((fit, Kind::Connection, name.len()));
                ((rank, at, 0), Place::Connection(self))
            });
        let names = self.names.iter().flat_map(|names| {
            let mut found = names.find(wanted);
            keep_first(&mut found, |it| *it);
            found.into_iter().map(|it| {
                let kind = match it.of {
                    NameOf::Object => Kind::Object,
                    NameOf::Column => Kind::Column,
                    NameOf::Function => Kind::Function,
                };
                let rank = rank((it.fit, kind, it.length));
                ((rank, at, it.line), Place::Name(self, names, it.line))
            })
        });
        names.chain(this).collect()
    }
}

impl SearchedConnection {
    fn label_of(&self, names: &Names, line: usize) -> Label {
        let name = SharedString::from(names.shown(line).to_owned());
        match names.what(line) {
            NameOf::Object => Label {
                icon: self.face.logo.into(),
                name,
                detail: self.detail(self.face.name.clone()),
            },
            NameOf::Column => Label {
                icon: IconName::DetailsPanel.into(),
                name,
                detail: self.detail(format!("column in {}", self.face.name)),
            },
            NameOf::Function => Label {
                icon: IconName::Terminal.into(),
                name,
                detail: self.detail(format!("function in {}", self.face.name)),
            },
        }
    }

    fn detail(&self, words: impl Into<SharedString>) -> Detail {
        Detail {
            environment: Some(self.face.environment),
            ..Detail::words(words)
        }
    }
}

impl Item {
    pub fn new(
        (target, kind): (Target, Kind),
        label: Label,
        connection: Option<ConnectionId>,
    ) -> Self {
        Self {
            target,
            kind,
            folded: folded(&label.name),
            label,
            connection,
        }
    }

    fn label_on(&self, connection: Option<&SearchedConnection>) -> Label {
        let mut label = self.label.clone();
        if let (Some(words), Some(connection)) = (&label.detail.words, connection) {
            label.detail = connection.detail(format!("{words} on {}", connection.face.name));
        }
        label
    }

    fn rank(&self, wanted: &[Wanted<'_>], closeness: Closeness) -> Option<Rank> {
        let candidate = Candidate {
            folded: &self.folded,
            name: 0,
        };
        Some(Rank {
            fit: fit(wanted, candidate)?,
            closeness,
            kind: self.kind,
            length: match self.kind {
                // The latest one is worth more than the shortest one.
                Kind::Run => 0,
                Kind::Object
                | Kind::Connection
                | Kind::Tab
                | Kind::Column
                | Kind::Function
                | Kind::SavedQuery => self.folded.len(),
            },
        })
    }
}

impl Place<'_> {
    fn found(self, wanted: &[Wanted<'_>]) -> Found {
        let (target, label) = match self {
            Self::Connection(SearchedConnection { id, face, .. }) => {
                let label = Label {
                    icon: face.logo.into(),
                    name: face.name.clone(),
                    detail: Detail {
                        words: None,
                        environment: Some(face.environment),
                    },
                };
                (Target::Connection(*id), label)
            }
            Self::Name(connection, names, line) => (
                Target::Object(connection.id, names.object(line).clone()),
                connection.label_of(names, line),
            ),
            Self::Item(item, on) => (item.target.clone(), item.label_on(on)),
        };
        let column = match self {
            Self::Name(_, names, line) => names.column(line),
            Self::Connection(_) | Self::Item(..) => None,
        };
        Found {
            target,
            column: column.map(|name| name.to_owned().into()),
            matched: matched(wanted, &label.name),
            label,
        }
    }
}
