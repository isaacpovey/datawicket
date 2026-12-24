use std::mem;

use datawicket_core::catalog::PathKind;
use indexmap::IndexMap;
use mongodb::bson::RawDocument;

use super::values::{Path, Sampled, Values};

/// How many names a path has at most.
pub(super) const MAX_DEPTH: usize = 8;
/// With more different names than this, they are ids and not fields.
const MAX_NAMES: usize = 200;
const ANY_NAME: &str = "*";
/// What everything kept from one sample may take.
pub(super) const MAX_BYTES: usize = 16 * 1024 * 1024;
/// About what a field takes besides its path and examples, with its counts of each type and a bit
/// for each document.
const FIELD_BYTES: usize = 2048;

/// Counts what a sample holds one document at a time, so that no document is kept.
pub(super) struct Tally {
    count: u16,
    documents: Documents,
    space: Space,
}

pub(super) struct Space(usize);

/// Where in a document something is.
pub(super) struct Place<'a> {
    pub space: &'a mut Space,
    /// The number of the whole one.
    pub document: u16,
    pub depth: usize,
    pub path_bytes: usize,
}

/// The documents at one path: the whole ones, or those that one field holds.
#[derive(Default)]
pub(super) struct Documents {
    names: Names,
}

enum Names {
    Fields(IndexMap<String, Values>),
    Ids(Box<Values>),
}

impl Default for Tally {
    fn default() -> Self {
        Self {
            count: 0,
            documents: Documents::default(),
            space: Space(MAX_BYTES),
        }
    }
}

impl Tally {
    pub(super) fn add(&mut self, document: &RawDocument) {
        let place = Place {
            space: &mut self.space,
            document: self.count,
            depth: 1,
            path_bytes: 0,
        };
        self.documents.add(document, place);
        self.count += 1;
    }

    pub(super) fn count(&self) -> u32 {
        self.count.into()
    }

    pub(super) fn bytes(&self) -> usize {
        MAX_BYTES - self.space.0
    }

    /// Each field comes before the ones inside it.
    pub(super) fn into_fields(self) -> Vec<Sampled> {
        let count = self.count();
        self.documents.into_fields(&Path::default(), count)
    }
}

impl Space {
    pub(super) fn take(&mut self, bytes: usize) -> bool {
        let left = self.0.checked_sub(bytes);
        self.0 = left.unwrap_or(self.0);
        left.is_some()
    }
}

impl Place<'_> {
    pub(super) fn again(&mut self) -> Place<'_> {
        Place {
            space: self.space,
            ..*self
        }
    }

    fn at(&mut self, name: &str) -> Place<'_> {
        Place {
            path_bytes: self.path_bytes + name.len(),
            ..self.again()
        }
    }

    pub(super) fn is_deepest(&self) -> bool {
        self.depth == MAX_DEPTH
    }
}

impl Documents {
    pub(super) fn add(&mut self, document: &RawDocument, mut place: Place<'_>) {
        let mut index = 0;
        // Nothing can be found behind a broken field
        for element in document.iter_elements().map_while(Result::ok) {
            let name = element.key().as_str();
            // A whole document has fields, however many
            if place.depth > 1 {
                self.names.make_room_for(name);
            }
            let new = New {
                name,
                index,
                path_bytes: place.path_bytes,
            };
            if !self.names.keep(new, place.space) && place.depth > 1 {
                self.names.merge_for_space();
            }
            if let Some(found) = self.names.found(name) {
                index = found.index + 1;
                found.values.add(&element, place.at(found.name));
            }
        }
    }

    pub(super) fn merge(&mut self, other: Self) {
        match other.names {
            Names::Ids(values) => {
                let mut ids = mem::take(&mut self.names).into_ids();
                ids.merge(*values);
                self.names = Names::Ids(Box::new(ids));
            }
            Names::Fields(fields) => {
                for (name, values) in fields {
                    self.names.make_room_for(&name);
                    match &mut self.names {
                        Names::Ids(ids) => ids.merge(values),
                        Names::Fields(fields) => fields.entry(name).or_default().merge(values),
                    }
                }
            }
        }
    }

    pub(super) fn into_fields(self, path: &Path, documents: u32) -> Vec<Sampled> {
        let inside = |name: String| Path {
            names: [&*path.names, &[name]].concat(),
            ..*path
        };
        match self.names {
            Names::Ids(values) => {
                let path = Path {
                    kind: PathKind::MergedNames,
                    ..inside(ANY_NAME.to_owned())
                };
                values.into_fields(path, documents)
            }
            Names::Fields(fields) => fields
                .into_iter()
                .flat_map(|(name, values)| values.into_fields(inside(name), documents))
                .collect(),
        }
    }
}

#[derive(Clone, Copy)]
struct New<'a> {
    name: &'a str,
    index: usize,
    path_bytes: usize,
}

struct Found<'a> {
    name: &'a str,
    index: usize,
    values: &'a mut Values,
}

impl Default for Names {
    fn default() -> Self {
        Self::Fields(IndexMap::new())
    }
}

impl Names {
    fn make_room_for(&mut self, name: &str) {
        if let Self::Fields(fields) = self
            && fields.len() == MAX_NAMES
            && !fields.contains_key(name)
        {
            self.become_ids();
        }
    }

    /// A new field goes behind the one it follows in its document. `false` without space for it.
    fn keep(&mut self, new: New<'_>, space: &mut Space) -> bool {
        let Self::Fields(fields) = self else {
            return true;
        };
        if fields.contains_key(new.name) {
            return true;
        }
        let has_space = space.take(FIELD_BYTES + new.path_bytes + new.name.len());
        if has_space {
            fields.shift_insert(new.index, new.name.to_owned(), Values::default());
        }
        has_space
    }

    fn found(&mut self, name: &str) -> Option<Found<'_>> {
        match self {
            Self::Ids(values) => Some(Found {
                name: ANY_NAME,
                index: 0,
                values,
            }),
            Self::Fields(fields) => {
                let (index, name, values) = fields.get_full_mut(name)?;
                Some(Found {
                    name,
                    index,
                    values,
                })
            }
        }
    }

    /// Without space for a new name, what is already here stands for it too.
    fn merge_for_space(&mut self) {
        if matches!(self, Self::Fields(fields) if !fields.is_empty()) {
            self.become_ids();
        }
    }

    fn become_ids(&mut self) {
        *self = Self::Ids(Box::new(mem::take(self).into_ids()));
    }

    /// Everything that the names hold, as if they all were one.
    fn into_ids(self) -> Values {
        match self {
            Self::Ids(ids) => *ids,
            Self::Fields(fields) => {
                let mut ids = Values::default();
                fields.into_values().for_each(|values| ids.merge(values));
                ids
            }
        }
    }
}
