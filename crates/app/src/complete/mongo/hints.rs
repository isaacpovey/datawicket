use std::{cell::RefCell, collections::HashSet, ops::Range, sync::Arc};

use datawicket_core::catalog::ObjectRef;

use super::{
    FOLLOWED_BYTES,
    catalog::{Catalog, Samples, World},
    nearest::nearest,
    offer::is_member_of_all,
    reader::{Call, Reader, Type},
    role::Role,
    shape::{Found, Origin, Shape, Through},
    tree::{Id, Tree},
};

/// More of them would say that something else is wrong.
const MOST_HINTS: usize = 50;

/// Can take a few milliseconds. Never call it on the UI thread.
#[derive(Clone, Copy)]
pub struct HintRequest<'a> {
    pub text: &'a str,
    /// Nothing is said about a name that is still being typed here.
    pub typed_at: Option<usize>,
    pub catalog: &'a Catalog,
    pub samples: &'a Samples,
    /// What `db` means.
    pub database: &'a str,
}

#[derive(Debug, Default)]
pub struct Hints {
    /// In the order of the text.
    pub found: Vec<Hint>,
    /// With a sample of these, there could be more.
    pub unsampled: Vec<ObjectRef>,
}

/// A field that no sampled document has. It can still be there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hint {
    pub range: Range<usize>,
    pub name: String,
    /// What it could be a slip of.
    pub nearest: Option<String>,
    /// The sample that says so.
    pub origin: Arc<Origin>,
}

/// A name in the script that has to be a field already.
struct Use<'a> {
    range: Range<usize>,
    path: &'a str,
    shape: Arc<Shape>,
    through: Through,
}

/// What a script does with the names of fields.
struct Uses<'a> {
    reader: &'a Reader<'a>,
    found: Vec<Use<'a>>,
    /// The keys of objects that are in `found`. Any other key can make a new field.
    keys: HashSet<Id>,
    /// The fields that the script may write itself.
    written: HashSet<&'a str>,
    /// The variables that it gives fields whose names are only known once it runs.
    changed: HashSet<&'a str>,
}

pub fn find_hints(request: HintRequest<'_>) -> Hints {
    let HintRequest {
        text,
        typed_at,
        catalog,
        samples,
        database,
    } = request;
    if text.len() > FOLLOWED_BYTES {
        return Hints::default();
    }
    // A half typed script can mean something else once it is finished
    let Some(tree) = Tree::parse(text).filter(|tree| !tree.has_errors) else {
        return Hints::default();
    };
    let world = World {
        catalog,
        samples,
        database,
        unsampled: RefCell::default(),
    };
    let reader = Reader::new(&tree, &world);
    let found = Uses::find(&reader).unseen(typed_at);
    Hints {
        found,
        unsampled: world.unsampled.take().into_iter().collect(),
    }
}

impl<'a> Uses<'a> {
    fn find(reader: &'a Reader<'a>) -> Self {
        let mut uses = Self {
            reader,
            found: vec![],
            keys: HashSet::new(),
            written: HashSet::new(),
            changed: HashSet::new(),
        };
        let tree = reader.tree;
        let assigned = tree.ids().filter(|id| uses.is_assigned(*id));
        let unknown = assigned.filter(|id| uses.member_name(*id).is_none());
        uses.changed = unknown.filter_map(|id| uses.variable(id)).collect();
        for id in tree.ids() {
            match tree.kind(id) {
                "call_expression" => uses.read_call(id),
                "member_expression" | "subscript_expression" => uses.read_member(id),
                _ => {}
            }
        }
        for id in tree.ids() {
            let is_key = matches!(tree.kind(id), "pair" | "shorthand_property_identifier");
            if is_key && !uses.keys.contains(&id) {
                uses.written.extend(tree.key(id).map(first_name));
            }
        }
        uses
    }

    fn read_call(&mut self, id: Id) {
        let Some(call) = self.reader.call(id) else {
            return;
        };
        let filter = self.reader.given(call, "filter");
        let filter = filter.filter(|_| self.can_write_filter(call));
        let written = filter.map_or_else(HashSet::new, |filter| self.compared(filter));
        let arguments = self.reader.tree.children(call.arguments).iter();
        let mut left: Vec<_> = arguments
            .enumerate()
            .map(|(position, argument)| (*argument, self.reader.argument_role(call, position)))
            .collect();
        while let Some((id, role)) = left.pop() {
            if role == Role::Other {
                continue;
            }
            if !written.contains(&id) {
                self.read_part(id, &role);
            }
            for inside in self.reader.tree.children(id) {
                let role = self.reader.inside(role.clone(), (id, *inside));
                left.push((*inside, role));
            }
        }
    }

    /// Whether the call makes a new document from its filter when it finds none, or can. A
    /// replacement only takes the `_id` from it.
    fn can_write_filter(&self, call: Call<'_>) -> bool {
        let given = |parameter| self.reader.given(call, parameter);
        let Some(options) = given("options").filter(|_| given("update").is_some()) else {
            return false;
        };
        self.reader.fields(options).is_none_or(|options| {
            let mut upsert = options.iter().filter(|(name, _)| *name == "upsert");
            upsert.any(|(_, value)| self.reader.tree.source(*value) != "false")
        })
    }

    /// The parts of a filter that go into a new document.
    fn compared(&self, filter: Id) -> HashSet<Id> {
        let tree = self.reader.tree;
        let mut compared = HashSet::new();
        let mut left = tree.children(filter).to_vec();
        while let Some(pair) = left.pop() {
            match (tree.key(pair), tree.child(pair, "value")) {
                (Some("$and"), Some(filters)) => {
                    let filters = tree.children(filters).iter();
                    left.extend(filters.flat_map(|filter| tree.children(*filter)));
                }
                _ if self.is_compared(pair) => _ = compared.insert(pair),
                _ => {}
            }
        }
        compared
    }

    /// Whether this says what a field is equal to, or can.
    fn is_compared(&self, pair: Id) -> bool {
        let tree = self.reader.tree;
        let Some(value) = tree.child(pair, "value").map(|it| self.reader.literal(it)) else {
            return false;
        };
        match tree.kind(value) {
            "regex" => false,
            "object" => self.reader.fields(value).is_none_or(|fields| {
                let mut names = fields.iter().map(|(name, _)| *name);
                names.any(|name| !name.starts_with('$') || matches!(name, "$eq" | "$all"))
            }),
            _ => true,
        }
    }

    fn read_part(&mut self, id: Id, role: &Role) {
        let tree = self.reader.tree;
        match (tree.kind(id), role) {
            ("pair", Role::Filter(Some(shape)) | Role::ItemFilter(Some(shape))) => {
                self.read_key(id, shape)
            }
            ("pair", Role::Sort(Some(shape)) | Role::Projection(Some(shape))) => {
                let value = tree.child(id, "value");
                if value.and_then(|value| self.reader.takes(value)).is_some() {
                    self.read_key(id, shape);
                }
            }
            (
                "string",
                Role::Expression(Some(shape)) | Role::Path(Some(shape)) | Role::Unwind(Some(shape)),
            ) if !tree.is_child(id, "key") => {
                let path = tree.string(id).and_then(|text| text.strip_prefix('$'));
                self.add_text(id, (path, shape));
            }
            ("string", Role::FieldName(Some(shape))) => {
                self.add_text(id, (tree.string(id), shape));
            }
            _ => {}
        }
    }

    fn read_key(&mut self, pair: Id, shape: &Arc<Shape>) {
        let tree = self.reader.tree;
        self.keys.insert(pair);
        let Some(key) = tree.child(pair, "key") else {
            return;
        };
        match tree.kind(key) {
            "string" => self.add_text(key, (tree.string(key), shape)),
            _ => self.add((tree.range(key), tree.key(key)), (shape, Through::Arrays)),
        }
    }

    fn add_text(&mut self, id: Id, (path, shape): (Option<&'a str>, &Arc<Shape>)) {
        self.add((self.inside_quotes(id), path), (shape, Through::Arrays));
    }

    fn inside_quotes(&self, text: Id) -> Range<usize> {
        let Range { start, end } = self.reader.tree.range(text);
        start + 1..end - 1
    }

    fn add(
        &mut self,
        (range, path): (Range<usize>, Option<&'a str>),
        (shape, through): (&Arc<Shape>, Through),
    ) {
        // `items.$` stands for a position, and `$$NOW` for something that is no field
        let is_field = |path: &&str| !path.split('.').any(|name| name.starts_with('$'));
        self.found.extend(path.filter(is_field).map(|path| Use {
            range,
            path,
            shape: Arc::clone(shape),
            through,
        }));
    }

    fn read_member(&mut self, id: Id) {
        let tree = self.reader.tree;
        let member = tree.child(id, "object").zip(self.member_name(id));
        let Some((object, (range, name))) = member else {
            return;
        };
        if self.is_assigned(id) {
            self.written.insert(first_name(name));
        }
        let is_changed = || {
            self.variable(id)
                .is_some_and(|it| self.changed.contains(it))
        };
        if tree.is_child(id, "function") || is_member_of_all(name) || is_changed() {
            return;
        }
        if let Type::Value(part) = self.reader.type_of(object)
            && let Some(shape) = part.document(Through::Objects)
        {
            self.add((range, Some(name)), (shape, Through::Objects));
        }
    }

    fn is_assigned(&self, id: Id) -> bool {
        let tree = self.reader.tree;
        let above = tree.parent(id).map(|above| tree.kind(above));
        let is_member = matches!(tree.kind(id), "member_expression" | "subscript_expression");
        is_member && tree.is_child(id, "left") && above != Some("binary_expression")
    }

    /// The `user` of `user.plan.tier`.
    fn variable(&self, id: Id) -> Option<&'a str> {
        let tree = self.reader.tree;
        let objects = std::iter::successors(Some(id), |id| tree.child(*id, "object"));
        let variable = objects.last().filter(|id| tree.kind(*id) == "identifier");
        variable.map(|id| tree.source(id))
    }

    /// Behind the dot, or between the brackets when it is known before the script runs.
    fn member_name(&self, id: Id) -> Option<(Range<usize>, &'a str)> {
        let tree = self.reader.tree;
        if let Some(property) = tree.child(id, "property") {
            return Some((tree.range(property), tree.source(property)));
        }
        let index = tree.child(id, "index")?;
        let name = tree.string(self.reader.literal(index))?;
        let range = match tree.string(index) {
            Some(_) => self.inside_quotes(index),
            None => tree.range(index),
        };
        Some((range, name))
    }

    fn unseen(self, typed_at: Option<usize>) -> Vec<Hint> {
        let mut unseen: Vec<_> = self
            .found
            .into_iter()
            .filter(|it| typed_at.is_none_or(|at| at < it.range.start || it.range.end < at))
            .filter(|it| !self.written.contains(first_name(it.path)))
            .filter(|it| match it.through {
                Through::Arrays => matches!(it.shape.find(it.path), Found::Missing),
                Through::Objects => matches!(it.shape.field(it.path), Found::Missing),
            })
            .collect();
        unseen.sort_by_key(|it| it.range.start);
        unseen.dedup_by_key(|it| it.range.start);
        let hints = unseen.into_iter().filter_map(|it| {
            let origin = it.shape.origin.clone().filter(|it| it.is_enough())?;
            Some(Hint {
                nearest: nearest(it.path, &it.shape.paths(it.through)),
                name: it.path.to_owned(),
                range: it.range,
                origin,
            })
        });
        hints.take(MOST_HINTS).collect()
    }
}

fn first_name(path: &str) -> &str {
    path.split('.').next().unwrap_or(path)
}
