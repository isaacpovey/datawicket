//! Which rows the Agents page has, and what a choice in one of them does.

use std::{collections::BTreeSet, ops::Range};

use datawicket_access::Effect;
use datawicket_core::{
    connection::{AgentId, ConnectionId, Environment, FolderId},
    operation::Risk,
};

use super::known::{SavedAccess, SavedLevels};
use crate::{
    saved_tree::{Entry, SavedTree},
    sidebar::{Fold, FolderRow},
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Row {
    AgentsHead,
    Agent(AgentId),
    /// Its seal is not good.
    ChangedAgent(AgentId),
    NoAgents,
    BlockedHead {
        agents: usize,
        fold: Fold,
    },
    Blocked(AgentId),
    LevelsHead,
    Folder(FolderRow),
    Levels {
        connection: ConnectionId,
        depth: usize,
    },
    /// The levels of the connection above were changed outside the app.
    ChangedLevels(ConnectionId),
    NoConnections,
    Footnote,
}

/// What the keyboard can point at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowKey {
    Agent(AgentId),
    ChangedAgent(AgentId),
    BlockedHead,
    Folder(FolderId),
    Levels(ConnectionId),
    ChangedLevels(ConnectionId),
}

impl Row {
    pub fn key(&self) -> Option<RowKey> {
        match self {
            Self::Agent(id) | Self::Blocked(id) => Some(RowKey::Agent(*id)),
            Self::ChangedAgent(id) => Some(RowKey::ChangedAgent(*id)),
            Self::BlockedHead { .. } => Some(RowKey::BlockedHead),
            Self::Folder(folder) => Some(RowKey::Folder(folder.id)),
            Self::Levels { connection, .. } => Some(RowKey::Levels(*connection)),
            Self::ChangedLevels(connection) => Some(RowKey::ChangedLevels(*connection)),
            Self::AgentsHead
            | Self::NoAgents
            | Self::LevelsHead
            | Self::NoConnections
            | Self::Footnote => None,
        }
    }
}

pub struct Listing<'a> {
    pub access: &'a SavedAccess,
    pub saved: &'a SavedTree,
    pub collapsed: &'a BTreeSet<FolderId>,
    pub blocked: Fold,
}

impl Listing<'_> {
    pub fn rows(&self) -> Vec<Row> {
        let agents = self.agents();
        let levels = self.levels_in((None, 0));
        let or = |rows: Vec<Row>, none: Row| match rows.is_empty() {
            true => vec![none],
            false => rows,
        };
        [
            vec![Row::AgentsHead],
            or(agents, Row::NoAgents),
            self.blocked(),
            vec![Row::LevelsHead],
            or(levels, Row::NoConnections),
            vec![Row::Footnote],
        ]
        .concat()
    }

    fn agents(&self) -> Vec<Row> {
        let let_in = self.access.let_in().map(|agent| Row::Agent(agent.id));
        let changed = self.access.changed_outside.iter().copied();
        let_in.chain(changed.map(Row::ChangedAgent)).collect()
    }

    fn blocked(&self) -> Vec<Row> {
        let blocked: Vec<_> = self
            .access
            .blocked()
            .map(|agent| Row::Blocked(agent.id))
            .collect();
        let head = Row::BlockedHead {
            agents: blocked.len(),
            fold: self.blocked,
        };
        match (blocked.is_empty(), self.blocked) {
            (true, Fold::Open | Fold::Collapsed) => vec![],
            (false, Fold::Collapsed) => vec![head],
            (false, Fold::Open) => [vec![head], blocked].concat(),
        }
    }

    fn levels_in(&self, (folder, depth): (Option<FolderId>, usize)) -> Vec<Row> {
        let entries = self.saved.inside(folder).into_iter();
        let rows = entries.flat_map(|entry| match entry {
            Entry::Connection(connection) => self.levels_of((connection.id, depth)),
            Entry::Folder(folder) => {
                let fold = match self.collapsed.contains(&folder.id) {
                    true => Fold::Collapsed,
                    false => Fold::Open,
                };
                let head = Row::Folder(FolderRow {
                    id: folder.id,
                    depth,
                    name: folder.name.clone().into(),
                    connections: self.saved.connections_in(folder.id),
                    fold,
                });
                let below = match fold {
                    Fold::Open => self.levels_in((Some(folder.id), depth + 1)),
                    Fold::Collapsed => vec![],
                };
                [vec![head], below].concat()
            }
        });
        rows.collect()
    }

    fn levels_of(&self, (connection, depth): (ConnectionId, usize)) -> Vec<Row> {
        let levels = Row::Levels { connection, depth };
        match self.access.levels_of(connection) {
            Some(SavedLevels::ChangedOutside) => vec![levels, Row::ChangedLevels(connection)],
            Some(SavedLevels::Set(_)) | None => vec![levels],
        }
    }
}

/// The part of `old` that became the part of `new`, so that the rest of a list stays where it is.
pub fn difference(old: &[Row], new: &[Row]) -> (Range<usize>, usize) {
    let start = old.iter().zip(new).take_while(|(a, b)| a == b).count();
    let same = old.iter().skip(start).rev();
    let same = same.zip(new.iter().skip(start).rev());
    let end = same.take_while(|(a, b)| a == b).count();
    (start..old.len() - end, new.len() - end - start)
}

/// One of the nine choices of a connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cell {
    pub risk: Risk,
    pub effect: Effect,
}

/// From left to right.
pub const CELLS: [Cell; 9] = {
    const fn cell(risk: Risk, effect: Effect) -> Cell {
        Cell { risk, effect }
    }
    [
        cell(Risk::Read, Effect::Allow),
        cell(Risk::Read, Effect::Ask),
        cell(Risk::Read, Effect::Deny),
        cell(Risk::Change, Effect::Allow),
        cell(Risk::Change, Effect::Ask),
        cell(Risk::Change, Effect::Deny),
        cell(Risk::High, Effect::Allow),
        cell(Risk::High, Effect::Ask),
        cell(Risk::High, Effect::Deny),
    ]
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Choice {
    /// Also when it is shown as set. An earlier choice may not be shown yet.
    Save,
    /// It is shown as set, but an earlier choice may have taken it back.
    AskUnlessSet,
    AskFirst,
}

pub fn choice((levels, environment): (SavedLevels, Environment), cell: Cell) -> Choice {
    let is_set = match levels {
        SavedLevels::Set(levels) => levels.effect(cell.risk) == cell.effect,
        SavedLevels::ChangedOutside => false,
    };
    match (environment, cell.risk, cell.effect) {
        (Environment::Production, Risk::Change | Risk::High, Effect::Allow) => match is_set {
            true => Choice::AskUnlessSet,
            false => Choice::AskFirst,
        },
        (
            Environment::Development | Environment::Staging | Environment::Production,
            Risk::Read | Risk::Change | Risk::High,
            Effect::Allow | Effect::Ask | Effect::Deny,
        ) => Choice::Save,
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use datawicket_access::Levels;
    use datawicket_runtime::AgentAccess;
    use datawicket_store::Item;

    use super::*;
    use crate::test_world::outline::{named, tree};

    const CAREFUL: Levels = Levels {
        read: Effect::Allow,
        change: Effect::Ask,
        high: Effect::Deny,
    };

    fn access(levels: HashMap<ConnectionId, SavedLevels>) -> SavedAccess {
        SavedAccess {
            agents: vec![],
            changed_outside: vec![],
            levels,
            grants: vec![],
            access: AgentAccess::On,
        }
    }

    /// How deep each folder and connection is, and how many connections a folder has.
    fn depths_and_counts(rows: &[Row]) -> Vec<(usize, usize)> {
        let lines = rows.iter().filter_map(|row| {
            if let Row::Folder(folder) = row {
                return Some((folder.depth, folder.connections));
            }
            let Row::Levels { depth, .. } = row else {
                return None;
            };
            Some((*depth, 0))
        });
        lines.collect()
    }

    #[test]
    fn a_closed_folder_hides_its_connections_and_counts_them() {
        let saved = tree("Shop/\n  Reports/\n    sales\n  orders\nplain");
        let Item::Folder(shop) = named(&saved, "Shop") else {
            panic!("it is a folder");
        };
        let rows = |collapsed: &[FolderId]| {
            Listing {
                access: &access(HashMap::new()),
                saved: &saved,
                collapsed: &collapsed.iter().copied().collect(),
                blocked: Fold::Collapsed,
            }
            .rows()
        };
        let open = rows(&[]);
        assert_eq!(
            depths_and_counts(&open),
            [(0, 2), (1, 1), (2, 0), (1, 0), (0, 0)]
        );
        let closed = rows(&[shop]);
        assert_eq!(depths_and_counts(&closed), [(0, 2), (0, 0)]);
        assert_eq!(difference(&open, &closed), (3..7, 1));
    }

    #[test]
    fn levels_changed_outside_say_so_below_their_connection() {
        let saved = tree("orders");
        let connection = saved.connections[0].id;
        let access = access(HashMap::from([(connection, SavedLevels::ChangedOutside)]));
        let rows = Listing {
            access: &access,
            saved: &saved,
            collapsed: &BTreeSet::new(),
            blocked: Fold::Collapsed,
        }
        .rows();
        let depth = 0;
        assert!(rows.contains(&Row::Levels { connection, depth }));
        assert!(rows.contains(&Row::ChangedLevels(connection)));
    }

    #[test]
    fn only_opening_up_production_asks_first() {
        let set = SavedLevels::Set(CAREFUL);
        let open = SavedLevels::Set(Levels {
            high: Effect::Allow,
            ..CAREFUL
        });
        let production = Environment::Production;
        for (levels, environment, risk, effect, expected) in [
            (
                set,
                production,
                Risk::Change,
                Effect::Allow,
                Choice::AskFirst,
            ),
            (set, production, Risk::High, Effect::Allow, Choice::AskFirst),
            (set, production, Risk::High, Effect::Ask, Choice::Save),
            (set, production, Risk::Read, Effect::Ask, Choice::Save),
            (
                open,
                production,
                Risk::High,
                Effect::Allow,
                Choice::AskUnlessSet,
            ),
            (
                set,
                Environment::Staging,
                Risk::High,
                Effect::Allow,
                Choice::Save,
            ),
            (
                SavedLevels::ChangedOutside,
                Environment::Development,
                Risk::High,
                SavedLevels::ChangedOutside.that_apply().high,
                Choice::Save,
            ),
        ] {
            let cell = Cell { risk, effect };
            assert_eq!(choice((levels, environment), cell), expected, "{cell:?}");
        }
    }

    #[test]
    fn a_list_keeps_what_did_not_change() {
        let head = [Row::AgentsHead, Row::NoAgents, Row::Footnote];
        assert_eq!(difference(&head, &head), (3..3, 0));
        assert_eq!(difference(&[], &head), (0..0, 3));
        let changed = [Row::AgentsHead, Row::LevelsHead, Row::Footnote];
        assert_eq!(difference(&head, &changed), (1..2, 1));
        let twice = [Row::NoAgents, Row::NoAgents];
        assert_eq!(difference(&twice[..1], &twice), (1..1, 1));
    }
}
