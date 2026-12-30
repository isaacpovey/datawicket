use std::{collections::BTreeSet, sync::Arc};

use datawicket_core::connection::{ConnectionId, FolderId};
use datawicket_store::Item;
use gpui::SharedString;

use super::objects::{Contents, Object};
use crate::saved_tree::{Entry, SavedTree};

/// One line of the list.
#[derive(Debug, Clone, PartialEq)]
pub enum Row {
    Folder(FolderRow),
    Connection {
        id: ConnectionId,
        depth: usize,
    },
    Object {
        connection: ConnectionId,
        depth: usize,
        object: Object,
    },
    /// Says why there are no objects to list.
    Note {
        connection: ConnectionId,
        depth: usize,
        note: Note,
    },
    ChangedOutside(ConnectionId),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FolderRow {
    pub id: FolderId,
    pub depth: usize,
    pub name: SharedString,
    /// How many are in it and the folders in it.
    pub connections: usize,
    pub fold: Fold,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fold {
    Open,
    Collapsed,
}

impl Fold {
    pub fn other(self) -> Self {
        match self {
            Self::Open => Self::Collapsed,
            Self::Collapsed => Self::Open,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Note {
    Loading,
    Empty,
    NeedsAwsSignIn,
    WaitingForBrowser,
    NeedsPassword,
    Failed(SharedString),
}

impl Note {
    pub fn text(&self) -> &'static str {
        match self {
            Self::Loading => "Loading…",
            Self::Empty => "Nothing in it yet",
            Self::NeedsAwsSignIn => "Sign in to AWS",
            Self::WaitingForBrowser => "Finish in browser",
            Self::NeedsPassword => "Enter the password",
            Self::Failed(_) => "Not listed. Try again",
        }
    }
}

pub const CHANGED_OUTSIDE: &str = "Changed outside DataWicket";

/// Stays the same when the rows around it change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RowKey {
    Item(Item),
    /// With the path of the object.
    Object(ConnectionId, Arc<[String]>),
    Note(ConnectionId),
    ChangedOutside(ConnectionId),
}

impl Row {
    pub fn key(&self) -> RowKey {
        match self {
            Self::Folder(FolderRow { id, .. }) => RowKey::Item(Item::Folder(*id)),
            Self::Connection { id, .. } => RowKey::Item(Item::Connection(*id)),
            Self::Object {
                connection, object, ..
            } => RowKey::Object(*connection, Arc::clone(&object.path)),
            Self::Note { connection, .. } => RowKey::Note(*connection),
            Self::ChangedOutside(id) => RowKey::ChangedOutside(*id),
        }
    }

    /// For a screen reader, which text that is only drawn does not reach.
    pub fn name(&self, saved: &SavedTree) -> Option<SharedString> {
        Some(match self {
            Self::Folder(FolderRow { name, fold, .. }) => match fold {
                Fold::Open => format!("{name}, open folder").into(),
                Fold::Collapsed => format!("{name}, closed folder").into(),
            },
            Self::Connection { id, .. } => saved.connection(*id)?.face.in_words(),
            Self::Object { object, .. } => match &object.estimated_rows {
                Some(rows) => format!("{}, about {rows} rows", object.name).into(),
                None => object.name.clone(),
            },
            Self::Note { note, .. } => note.text().into(),
            Self::ChangedOutside(_) => CHANGED_OUTSIDE.into(),
        })
    }
}

/// Everything that decides which rows there are.
pub struct Listing<'a, F> {
    pub saved: &'a SavedTree,
    pub collapsed: &'a BTreeSet<FolderId>,
    /// What a connection that is folded open lists.
    pub contents: F,
    /// In small letters. Empty shows everything.
    pub filter: &'a str,
}

/// Where in the tree the rows being made are.
#[derive(Clone, Copy)]
struct Place {
    folder: Option<FolderId>,
    depth: usize,
    /// A folder above matches, so everything in it is shown.
    is_in_a_match: bool,
}

impl<'a, F: Fn(ConnectionId) -> Option<&'a Contents>> Listing<'_, F> {
    pub fn rows(&self) -> Vec<Row> {
        let changed_outside = self.saved.changed_outside.iter().copied();
        let grouped = self.saved.sidebar_entries();
        let saved = grouped.as_ref().unwrap_or(self.saved);
        let listing = Listing {
            saved,
            contents: &self.contents,
            collapsed: self.collapsed,
            filter: self.filter,
        };
        listing
            .rows_in(Place {
                folder: None,
                depth: 0,
                is_in_a_match: false,
            })
            .into_iter()
            .chain(
                changed_outside
                    .filter(|_| self.filter.is_empty())
                    .map(Row::ChangedOutside),
            )
            .collect()
    }

    fn rows_in(&self, place: Place) -> Vec<Row> {
        self.saved
            .inside(place.folder)
            .into_iter()
            .flat_map(|entry| {
                let is_match = place.is_in_a_match || self.matches(entry.name());
                match entry {
                    Entry::Folder(folder) => self.folder_rows(
                        folder.id,
                        Place {
                            is_in_a_match: is_match,
                            ..place
                        },
                    ),
                    Entry::Connection(connection) => self.connection_rows(
                        connection.id,
                        Place {
                            is_in_a_match: is_match,
                            ..place
                        },
                    ),
                }
            })
            .collect()
    }

    fn matches(&self, name: &str) -> bool {
        self.filter.is_empty() || name.to_lowercase().contains(self.filter)
    }

    fn folder_rows(&self, id: FolderId, at: Place) -> Vec<Row> {
        // A match has to be seen, whatever is folded.
        let fold = match self.filter.is_empty() && self.collapsed.contains(&id) {
            true => Fold::Collapsed,
            false => Fold::Open,
        };
        let below = match fold {
            Fold::Open => self.rows_in(Place {
                folder: Some(id),
                depth: at.depth + 1,
                ..at
            }),
            Fold::Collapsed => vec![],
        };
        if !at.is_in_a_match && below.is_empty() {
            return vec![];
        }
        let folder = self.saved.folder(id).map(|folder| {
            Row::Folder(FolderRow {
                id,
                depth: at.depth,
                name: folder.name.clone().into(),
                connections: self.saved.connections_in(id),
                fold,
            })
        });
        folder.into_iter().chain(below).collect()
    }

    fn connection_rows(&self, id: ConnectionId, at: Place) -> Vec<Row> {
        let below = (self.contents)(id)
            .map(|contents| self.object_rows((id, at), contents))
            .unwrap_or_default();
        if !at.is_in_a_match && below.is_empty() {
            return vec![];
        }
        let connection = Row::Connection {
            id,
            depth: at.depth,
        };
        [connection].into_iter().chain(below).collect()
    }

    fn object_rows(
        &self,
        (connection, at): (ConnectionId, Place),
        contents: &Contents,
    ) -> Vec<Row> {
        let depth = at.depth;
        let note = match contents {
            Contents::Listed(objects) | Contents::Outdated(objects, _) if !objects.is_empty() => {
                return objects
                    .iter()
                    .filter(|object| self.matches(&object.name))
                    .map(|object| Row::Object {
                        connection,
                        depth,
                        object: object.clone(),
                    })
                    .collect();
            }
            Contents::Listed(_) | Contents::Outdated(..) => Note::Empty,
            Contents::Loading => Note::Loading,
            Contents::NeedsAwsSignIn => Note::NeedsAwsSignIn,
            Contents::WaitingForBrowser => Note::WaitingForBrowser,
            Contents::NeedsPassword => Note::NeedsPassword,
            Contents::Failed(reason) => Note::Failed(reason.clone()),
        };
        // It says nothing that a filter could match, so it must not keep its connection on screen.
        match at.is_in_a_match {
            true => vec![Row::Note {
                connection,
                depth,
                note,
            }],
            false => vec![],
        }
    }
}

#[cfg(test)]
pub mod tests {
    use datawicket_core::catalog::ObjectKind;

    use super::*;
    use crate::test_world::outline::{named, tree};

    const SAVED: &str = "
shop/
  shop local
  old/
    archive
activity
";

    #[derive(Default)]
    struct Case<'a> {
        filter: &'a str,
        collapsed: &'a [&'a str],
        /// The connection that is open, and what it lists.
        open: Option<(&'a str, Contents)>,
    }

    fn listed(case: &Case) -> Vec<String> {
        let saved = tree(SAVED);
        let collapsed = case
            .collapsed
            .iter()
            .filter_map(|name| match named(&saved, name) {
                Item::Folder(id) => Some(id),
                Item::Connection(_) => None,
            })
            .collect();
        let rows = Listing {
            saved: &saved,
            collapsed: &collapsed,
            contents: |id| {
                let (name, contents) = case.open.as_ref()?;
                (named(&saved, name) == Item::Connection(id)).then_some(contents)
            },
            filter: case.filter,
        }
        .rows();
        rows.iter().map(|row| line(&saved, row)).collect()
    }

    /// The row as text, two spaces for each step deeper.
    pub fn line(saved: &SavedTree, row: &Row) -> String {
        let (depth, text) = match row {
            Row::Folder(folder) => {
                let mark = match folder.fold {
                    Fold::Open => "v",
                    Fold::Collapsed => ">",
                };
                let count = folder.connections;
                (folder.depth, format!("{mark} {} {count}", folder.name))
            }
            Row::Connection { id, depth } => {
                (*depth, saved.connection(*id).unwrap().saved.name.clone())
            }
            Row::Object { object, depth, .. } => (*depth, format!("- {}", object.name)),
            Row::Note { note, depth, .. } => (*depth, format!("({note:?})")),
            Row::ChangedOutside(_) => (0, "changed outside".to_owned()),
        };
        format!("{}{text}", "  ".repeat(depth))
    }

    fn objects(names: &[&'static str]) -> Contents {
        let object = |name: &&'static str| Object {
            path: [(*name).to_owned()].into(),
            kind: ObjectKind::Table,
            name: (*name).into(),
            full_name: (*name).into(),
            estimated_rows: None,
        };
        Contents::Listed(names.iter().map(object).collect())
    }

    #[test]
    fn a_pair_shares_one_sidebar_row_until_unpaired() {
        use datawicket_core::connection::{Reader, ReaderSource};
        let mut saved = tree("shop/\n  writer\n  reader");
        let reader = saved.connections[1].id;
        saved.connections[0].saved.target.reader = Some(Reader {
            source: ReaderSource::Saved(reader),
            fallback: false,
        });
        let lines = |saved: &SavedTree| {
            let rows = Listing {
                saved,
                collapsed: &BTreeSet::new(),
                contents: |_| None,
                filter: "",
            }
            .rows();
            rows.iter().map(|row| line(saved, row)).collect::<Vec<_>>()
        };
        assert_eq!(lines(&saved), ["v shop 1", "  writer"]);
        assert_eq!(saved.in_order().len(), 2);
        saved.connections[0].saved.target.reader = None;
        assert_eq!(lines(&saved), ["v shop 2", "  writer", "  reader"]);
    }

    #[test]
    fn every_row_has_a_name_for_a_screen_reader() {
        let saved = tree(SAVED);
        let Item::Connection(connection) = named(&saved, "activity") else {
            panic!("activity is a connection");
        };
        let folder = |fold| {
            Row::Folder(FolderRow {
                id: FolderId::generate(),
                depth: 0,
                name: "shop".into(),
                connections: 2,
                fold,
            })
        };
        let object = |estimated_rows| Row::Object {
            connection,
            depth: 1,
            object: Object {
                path: ["orders".to_owned()].into(),
                kind: ObjectKind::Table,
                name: "orders".into(),
                full_name: "public.orders".into(),
                estimated_rows,
            },
        };
        let note = |note| Row::Note {
            connection,
            depth: 1,
            note,
        };
        let id = connection;
        let cases = [
            (folder(Fold::Open), "shop, open folder"),
            (folder(Fold::Collapsed), "shop, closed folder"),
            (
                Row::Connection { id, depth: 0 },
                "activity, PostgreSQL, dev",
            ),
            (object(Some("90k".into())), "orders, about 90k rows"),
            (object(None), "orders"),
            (note(Note::Empty), "Nothing in it yet"),
            (Row::ChangedOutside(id), "Changed outside DataWicket"),
        ];
        for (row, name) in cases {
            assert_eq!(row.name(&saved).as_deref(), Some(name));
        }
    }

    #[test]
    fn a_collapsed_folder_hides_what_is_in_it() {
        let all = [
            "v shop 2",
            "  shop local",
            "  v old 1",
            "    archive",
            "activity",
        ];
        assert_eq!(listed(&Case::default()), all);
        let case = |collapsed| Case {
            collapsed,
            ..Case::default()
        };
        let old = ["v shop 2", "  shop local", "  > old 1", "activity"];
        assert_eq!(listed(&case(&["old"])), old);
        assert_eq!(listed(&case(&["shop"])), ["> shop 2", "activity"]);
    }

    #[test]
    fn an_open_connection_lists_its_objects_or_says_why_not() {
        let below_activity = |contents| {
            let rows = listed(&Case {
                open: Some(("activity", contents)),
                ..Case::default()
            });
            rows[5..].to_vec()
        };
        let tables = below_activity(objects(&["orders", "customers"]));
        assert_eq!(tables, ["- orders", "- customers"]);
        assert_eq!(below_activity(objects(&[])), ["(Empty)"]);
        assert_eq!(below_activity(Contents::Loading), ["(Loading)"]);
        let failed = below_activity(Contents::Failed("lost".into()));
        assert_eq!(failed, [r#"(Failed("lost"))"#]);
    }

    #[test]
    fn a_filter_keeps_what_matches_and_everything_above_it() {
        let open = || Some(("shop local", objects(&["orders", "archive_2024"])));
        let filtered = |filter| {
            listed(&Case {
                filter,
                open: open(),
                collapsed: &["shop"],
            })
        };
        let archive = [
            "v shop 2",
            "  shop local",
            "  - archive_2024",
            "  v old 1",
            "    archive",
        ];
        assert_eq!(filtered("archive"), archive);
        assert_eq!(filtered("activity"), ["activity"]);
        assert_eq!(filtered("old"), ["v shop 2", "  v old 1", "    archive"]);
        assert_eq!(filtered("nothing like it"), <[&str; 0]>::default());
    }

    #[test]
    fn a_note_stays_with_a_connection_that_matches_and_does_not_keep_another() {
        let filtered = |filter| {
            listed(&Case {
                filter,
                open: Some(("activity", Contents::WaitingForBrowser)),
                ..Case::default()
            })
        };
        assert_eq!(filtered("activity"), ["activity", "(WaitingForBrowser)"]);
        assert_eq!(
            filtered("archive"),
            ["v shop 2", "  v old 1", "    archive"]
        );
    }
}
