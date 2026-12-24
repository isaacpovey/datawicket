use std::sync::Arc;

use datawicket_core::{
    catalog::{CompletionObject, Field, TypeShare},
    value::Value,
};
use datawicket_mongo::EXAMPLES;
use indexmap::IndexMap;

/// Of one sample. The rest of its fields are not known.
const MOST_FIELDS: usize = 5_000;
/// With fewer documents than this, a field that was not seen says nothing.
const ENOUGH_DOCUMENTS: f64 = 100.;
/// More than anybody reads through, also when the stages of a pipeline copy fields around.
const MOST_PATHS: usize = 5_000;
/// All of these together, in bytes. A name can be as long as the script.
const LONGEST_PATHS: usize = 500_000;
/// Longer than any path that people use.
const LONGEST_PATH: usize = 50;
/// Stands for names that are more like ids than like fields.
const ANY_NAME: &str = "*";
/// What the sample puts at the end of a text that it cut.
const CUT: char = '…';

/// The fields of the documents at one point in a script.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Shape {
    fields: IndexMap<String, Part>,
    /// It may have other fields too.
    pub is_open: bool,
    pub origin: Option<Arc<Origin>>,
}

/// The sample that the fields come from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Origin {
    pub collection: String,
    pub documents: u64,
}

impl Origin {
    /// Whether a field that is not in it says something.
    pub fn is_enough(&self) -> bool {
        self.counted() >= ENOUGH_DOCUMENTS
    }

    fn counted(&self) -> f64 {
        u32::try_from(self.documents).map_or(f64::MAX, f64::from)
    }
}

/// What is known about one field, or any other value.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Part {
    /// Such as `double | string`. Empty when it is not known.
    pub types: String,
    /// How often it is there within its parent. `None` when that is not known.
    presence: Option<f64>,
    /// All that it can be, when there are few.
    pub values: Arc<[Value]>,
    pub holds: Holds,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub enum Holds {
    #[default]
    Unknown,
    /// Only itself, such as a number.
    Nothing,
    Document(Arc<Shape>),
    List(Arc<Part>),
}

/// What a path leads to.
pub enum Found {
    Part(Part),
    /// It can be there.
    Unknown,
    /// It was never seen.
    Missing,
}

/// A field, and where it is.
#[derive(Clone)]
pub struct Path<'a> {
    pub names: Vec<&'a str>,
    pub part: &'a Part,
    /// How many of the documents have it, from 0.0 to 1.0.
    pub share: Option<f64>,
}

/// What a path can go through.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Through {
    Objects,
    /// Also through the items of an array, as the server does.
    Arrays,
}

/// The fields of a sample as a tree.
#[derive(Default)]
struct Draft<'a> {
    field: Option<&'a Field>,
    inside: IndexMap<&'a str, Draft<'a>>,
}

impl Draft<'_> {
    /// `documents` is how many could have had these fields.
    fn shape(&self, (documents, origin): (f64, &Arc<Origin>)) -> Shape {
        let mut shape = Shape {
            is_open: documents < ENOUGH_DOCUMENTS || self.inside.contains_key(ANY_NAME),
            origin: Some(Arc::clone(origin)),
            ..Shape::default()
        };
        for (name, draft) in &self.inside {
            if *name != ANY_NAME {
                let part = draft.part((documents, origin));
                shape.fields.insert((*name).to_owned(), part);
            }
        }
        shape
    }

    fn part(&self, (documents, origin): (f64, &Arc<Origin>)) -> Part {
        let Some(field) = self.field else {
            return Part::default();
        };
        let share = |is: fn(&str) -> bool| -> f64 {
            let types = field.types.iter().filter(|it| is(&it.name));
            types.map(|it| it.share).sum()
        };
        let (objects, arrays) = (share(is_object), share(is_array));
        let documents = documents * field.presence;
        let nothing = match documents < ENOUGH_DOCUMENTS {
            true => Holds::Unknown,
            false => Holds::Nothing,
        };
        let inside = || {
            let shape = self.shape((documents * (objects + arrays), origin));
            match self.inside.is_empty() {
                // It is empty, or too deep to be looked at
                true => Holds::Unknown,
                false => Holds::Document(Arc::new(shape)),
            }
        };
        let holds = match (arrays > 0., objects > 0.) {
            (true, _) => Holds::List(Arc::new(Part {
                types: item_types(field),
                holds: match field
                    .types
                    .iter()
                    .any(|it| is_array(&it.name) && it.name.contains("object"))
                {
                    true => inside(),
                    false => nothing,
                },
                ..Part::default()
            })),
            (false, true) => inside(),
            (false, false) if share(|name| name != "null") == 0. => Holds::Unknown,
            (false, false) => nothing,
        };
        Part {
            types: type_names(&field.types),
            presence: Some(field.presence),
            values: few_values(field),
            holds,
        }
    }
}

fn is_object(name: &str) -> bool {
    name == "object"
}

fn is_array(name: &str) -> bool {
    name.starts_with("array")
}

fn item_types(field: &Field) -> String {
    let types = field.types.iter().map(|it| &*it.name);
    let items = types.filter_map(|name| name.strip_prefix("array of "));
    items.collect::<Vec<_>>().join(" | ")
}

/// A field that is sometimes null is still a field of the other type.
fn type_names(types: &[TypeShare]) -> String {
    let names = types.iter().map(|it| &*it.name);
    let real: Vec<_> = names.clone().filter(|name| *name != "null").collect();
    match real.is_empty() {
        true => names.collect::<Vec<_>>().join(" | "),
        false => real.join(" | "),
    }
}

fn few_values(field: &Field) -> Arc<[Value]> {
    let is_whole = |value: &Value| match value {
        Value::Text(text) | Value::Tagged { text, .. } => !text.ends_with(CUT),
        // The sample cuts these without saying so
        Value::Bytes(_) => false,
        Value::Null
        | Value::Bool(_)
        | Value::Int32(_)
        | Value::Int64(_)
        | Value::Double(_)
        | Value::Decimal(_)
        | Value::Uuid(_)
        | Value::Date(_)
        | Value::Time(_)
        | Value::Timestamp(_)
        | Value::TimestampTz(_)
        | Value::Json(_)
        | Value::ObjectId(_)
        | Value::Array(_)
        | Value::Document(_) => true,
    };
    match field.examples.len() < EXAMPLES {
        true => field
            .examples
            .iter()
            .filter(|it| is_whole(it))
            .cloned()
            .collect(),
        false => Arc::default(),
    }
}

impl Shape {
    /// `None` when the collection could not be sampled, or has no documents.
    pub fn of(sampled: &CompletionObject) -> Option<Self> {
        let documents = sampled.sampled_documents.filter(|count| *count > 0)?;
        let mut root = Draft::default();
        for field in sampled.fields.iter().take(MOST_FIELDS) {
            let mut draft = &mut root;
            for name in field.path.iter().take(LONGEST_PATH) {
                draft = draft.inside.entry(name).or_default();
            }
            draft.field = Some(field);
        }
        let origin = Arc::new(Origin {
            collection: sampled.object.path.last()?.clone(),
            documents,
        });
        let mut shape = root.shape((origin.counted(), &origin));
        shape.is_open |= sampled.fields.len() > MOST_FIELDS;
        Some(shape)
    }

    /// Without fields yet, for what comes from documents that nothing is known about.
    pub fn unknown() -> Self {
        Self {
            is_open: true,
            ..Self::default()
        }
    }

    /// Without fields yet, for what comes from these documents.
    pub fn next(&self) -> Self {
        Self {
            is_open: self.is_open,
            origin: self.origin.clone(),
            ..Self::default()
        }
    }

    pub fn field(&self, name: &str) -> Found {
        match self.fields.get(name) {
            Some(part) => Found::Part(part.clone()),
            None if self.is_open => Found::Unknown,
            None => Found::Missing,
        }
    }

    /// Follows a path with dots, as the server does.
    pub fn find(&self, path: &str) -> Found {
        if path.split('.').count() > LONGEST_PATH {
            return Found::Unknown;
        }
        let mut names = path.split('.');
        let first = names.next().map_or(Found::Missing, |name| self.field(name));
        names.fold(first, |found, name| match found {
            Found::Part(part) => part.inside(name),
            Found::Unknown | Found::Missing => found,
        })
    }

    /// Each field comes before the ones inside it.
    pub fn paths(&self, through: Through) -> Vec<Path<'_>> {
        let mut paths = (vec![], 0);
        self.add_paths((&mut paths, through), (&[], Some(1.)));
        paths.0
    }

    fn add_paths<'a>(
        &'a self,
        (found, through): (&mut (Vec<Path<'a>>, usize), Through),
        (above, share): (&[&'a str], Option<f64>),
    ) {
        for (name, part) in &self.fields {
            let (paths, length) = &mut *found;
            let is_full = paths.len() == MOST_PATHS || *length > LONGEST_PATHS;
            if is_full || above.len() == LONGEST_PATH {
                return;
            }
            let path = Path {
                names: [above, &[name.as_str()]].concat(),
                part,
                share: part.share_within(share),
            };
            *length += path.names.iter().map(|name| name.len()).sum::<usize>();
            paths.push(path.clone());
            if let Some(inside) = part.document(through) {
                inside.add_paths((found, through), (&path.names, path.share));
            }
        }
    }

    /// Puts something at a path, also when nothing was there.
    pub fn set(&mut self, path: &str, part: Part) {
        let names: Vec<_> = path.splitn(LONGEST_PATH, '.').collect();
        self.set_at(&names, part);
    }

    fn set_at(&mut self, names: &[&str], part: Part) {
        match names {
            [] => {}
            [name] => {
                self.fields.insert((*name).to_owned(), part);
            }
            [name, inside @ ..] => {
                let above = self.fields.entry((*name).to_owned()).or_default();
                above.change_document(|shape| shape.set_at(inside, part));
            }
        }
    }

    /// Takes what these documents have at a path, and nothing beside it.
    pub fn copy(&mut self, path: &str, from: Option<&Self>) {
        let names: Vec<_> = path.splitn(LONGEST_PATH, '.').collect();
        match from {
            Some(from) => self.copy_at(&names, from),
            None => self.set_at(&names, Part::default()),
        }
    }

    fn copy_at(&mut self, names: &[&str], from: &Self) {
        let part = names.first().and_then(|name| from.fields.get(*name));
        let inside = part.and_then(|part| part.document(Through::Arrays));
        match (names, part, inside) {
            ([name], Some(part), _) => {
                self.fields.insert((*name).to_owned(), part.clone());
            }
            ([name, names @ ..], Some(part), Some(inside)) => {
                let above = self.fields.entry((*name).to_owned());
                let above = above.or_insert_with(|| {
                    let mut above = part.clone();
                    above.change_document(|shape| *shape = inside.next());
                    above
                });
                above.change_document(|shape| shape.copy_at(names, inside));
            }
            _ => self.set_at(names, Part::default()),
        }
    }

    pub fn remove(&mut self, path: &str) {
        let names: Vec<_> = path.splitn(LONGEST_PATH, '.').collect();
        self.remove_at(&names);
    }

    fn remove_at(&mut self, names: &[&str]) {
        match names {
            [] => {}
            [name] => {
                self.fields.shift_remove(*name);
            }
            [name, inside @ ..] => {
                let above = self.fields.get_mut(*name);
                if let Some(above) = above.filter(|it| it.document(Through::Arrays).is_some()) {
                    above.change_document(|shape| shape.remove_at(inside));
                }
            }
        }
    }
}

impl Part {
    pub fn of_type(types: &str) -> Self {
        Self {
            types: types.to_owned(),
            holds: Holds::Nothing,
            ..Self::default()
        }
    }

    pub fn of_document(shape: Option<Arc<Shape>>) -> Self {
        Self {
            types: "object".to_owned(),
            holds: shape.map_or(Holds::Unknown, Holds::Document),
            ..Self::default()
        }
    }

    pub fn list_of(item: Self) -> Self {
        Self {
            types: match item.types.is_empty() {
                true => "array".to_owned(),
                false => format!("array of {}", item.types),
            },
            holds: Holds::List(Arc::new(item)),
            ..Self::default()
        }
    }

    /// Without what is only true at one place in the documents.
    pub fn anywhere(self) -> Self {
        Self {
            presence: None,
            ..self
        }
    }

    /// The item of a list, and anything else as it is.
    pub fn item(&self) -> Self {
        match &self.holds {
            Holds::List(item) => Self {
                // The sample does not say which of them the items are
                values: Arc::clone(&self.values),
                ..Self::clone(item)
            },
            Holds::Unknown | Holds::Nothing | Holds::Document(_) => self.clone(),
        }
    }

    /// How many documents have it, when its parent is in this share of them.
    fn share_within(&self, parent: Option<f64>) -> Option<f64> {
        Some(parent? * self.presence?)
    }

    pub fn document(&self, through: Through) -> Option<&Arc<Shape>> {
        match (&self.holds, through) {
            (Holds::Document(shape), _) => Some(shape),
            (Holds::List(item), Through::Arrays) => match &item.holds {
                Holds::Document(shape) => Some(shape),
                Holds::Unknown | Holds::Nothing | Holds::List(_) => None,
            },
            (Holds::List(_), Through::Objects) | (Holds::Unknown | Holds::Nothing, _) => None,
        }
    }

    fn inside(&self, name: &str) -> Found {
        match &self.holds {
            Holds::Unknown => Found::Unknown,
            Holds::Nothing => Found::Missing,
            Holds::Document(shape) => shape.field(name),
            Holds::List(_) if name.bytes().all(|it| it.is_ascii_digit()) => {
                Found::Part(self.item())
            }
            Holds::List(item) => match &item.holds {
                Holds::Document(shape) => shape.field(name),
                Holds::Nothing => Found::Missing,
                Holds::Unknown | Holds::List(_) => Found::Unknown,
            },
        }
    }

    /// The document in it, or a new one that takes its place.
    fn change_document(&mut self, change: impl FnOnce(&mut Shape)) {
        let is_document = self.document(Through::Arrays).is_some();
        match &mut self.holds {
            Holds::Document(shape) => change(Arc::make_mut(shape)),
            Holds::List(item) if is_document => Arc::make_mut(item).change_document(change),
            Holds::List(_) | Holds::Unknown | Holds::Nothing => {
                let mut shape = Shape {
                    is_open: self.holds == Holds::Unknown,
                    ..Shape::default()
                };
                change(&mut shape);
                *self = Self::of_document(Some(Arc::new(shape)));
            }
        }
    }
}
