use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    rc::Rc,
    sync::Arc,
};

use datawicket_core::value::Value;
use datawicket_mongo::{ScriptObject, from_shell_text};

use super::{
    catalog::World,
    names::{Given, Names},
    shape::{Found, Holds, Part, Shape},
    tree::{Id, Tree},
};

/// How many values can lead to one another. Nobody writes more, and each takes a bit of stack.
const LONGEST_CHAIN: usize = 40;

/// How many stages and expressions of pipelines are followed in one script.
const MOST_STEPS: usize = 20_000;

/// The cursor methods that give the same documents again.
pub const SAME_DOCUMENTS: &[&str] = &[
    "sort",
    "limit",
    "skip",
    "hint",
    "collation",
    "maxTimeMS",
    "batchSize",
    "pretty",
];
/// The methods of a collection that find one document and change it.
pub const FIND_AND_CHANGE: &[&str] = &["findOneAndUpdate", "findOneAndReplace", "findOneAndDelete"];
/// Of an array, with what stays the same array and what gives one of its items.
const SAME_ITEMS: &[&str] = &[
    "concat",
    "filter",
    "reverse",
    "slice",
    "sort",
    "toReversed",
    "toSorted",
];
const ONE_ITEM: &[&str] = &["at", "find", "findLast", "pop", "shift"];
/// Methods with a function that gets each item.
const EACH_ITEM: &[&str] = &[
    "every",
    "filter",
    "find",
    "findIndex",
    "findLast",
    "findLastIndex",
    "flatMap",
    "forEach",
    "map",
    "some",
];

/// Documents at some point. `None` when nothing is known about them.
pub type Documents = Option<Arc<Shape>>;

/// What an expression in a script stands for. This is not a type checker: whatever it does not
/// know is [`Type::Unknown`].
#[derive(Debug, Clone, PartialEq)]
pub enum Type {
    Unknown,
    Database(String),
    Collection { database: String, name: String },
    Cursor(Documents),
    Value(Part),
}

/// Follows the values in one script.
pub struct Reader<'a> {
    pub tree: &'a Tree<'a>,
    pub world: &'a World<'a>,
    names: Names<'a>,
    known: RefCell<HashMap<Id, Type>>,
    chain: Cell<usize>,
    steps: Cell<usize>,
    /// The documents that go into each stage, by the array the stages are in.
    pub(super) stages: RefCell<HashMap<Id, Rc<HashMap<Id, Documents>>>>,
}

/// `object.method(arguments)`
#[derive(Clone, Copy)]
pub struct Call<'a> {
    pub object: Id,
    pub method: &'a str,
    pub arguments: Id,
}

impl<'a> Reader<'a> {
    pub fn new(tree: &'a Tree<'a>, world: &'a World<'a>) -> Self {
        Self {
            names: Names::find(tree),
            tree,
            world,
            known: RefCell::default(),
            chain: Cell::new(0),
            steps: Cell::new(MOST_STEPS),
            stages: RefCell::default(),
        }
    }

    pub fn call(&self, id: Id) -> Option<Call<'a>> {
        let tree = self.tree;
        let function = tree.child(id, "function")?;
        Some(Call {
            object: tree.child(function, "object")?,
            method: tree.source(tree.child(function, "property")?),
            arguments: tree.child(id, "arguments")?,
        })
    }

    pub fn type_of(&self, id: Id) -> Type {
        if let Some(known) = self.known.borrow().get(&id) {
            return known.clone();
        }
        let found = self.deeper(|| self.find_type(id)).flatten();
        let found = found.unwrap_or(Type::Unknown);
        self.known.borrow_mut().insert(id, found.clone());
        found
    }

    /// `None` when one thing already led to too many others.
    pub(super) fn deeper<T>(&self, find: impl FnOnce() -> T) -> Option<T> {
        let chain = self.chain.get();
        if chain == LONGEST_CHAIN {
            return None;
        }
        self.chain.set(chain + 1);
        let found = find();
        self.chain.set(chain);
        Some(found)
    }

    /// Whether there is time for one more. A name can stand for something that holds other names
    /// twice, and so on.
    pub(super) fn takes_step(&self) -> bool {
        let left = self.steps.get().checked_sub(1);
        self.steps.set(left.unwrap_or(0));
        left.is_some()
    }

    fn find_type(&self, id: Id) -> Option<Type> {
        let tree = self.tree;
        match tree.kind(id) {
            "identifier" => match self.names.given(tree, id) {
                None if tree.source(id) == "db" => self.first_database().map(Type::Database),
                Some(Given::Value(value)) => Some(self.type_of(value)),
                Some(Given::ItemOf(list)) => self.type_of(list).item(),
                Some(Given::ArgumentOf(function)) => self.argument_of(function),
                Some(Given::Unknown) | None => None,
            },
            "parenthesized_expression" | "await_expression" => {
                Some(self.type_of(*tree.children(id).first()?))
            }
            "member_expression" => {
                let object = self.type_of(tree.child(id, "object")?);
                object.member(tree.source(tree.child(id, "property")?))
            }
            "subscript_expression" => {
                let object = self.type_of(tree.child(id, "object")?);
                let index = tree.child(id, "index")?;
                match (self.text(index), &object) {
                    (Some(name), _) => object.member(&name),
                    (
                        None,
                        Type::Value(Part {
                            holds: Holds::List(_),
                            ..
                        }),
                    ) => object.item(),
                    (None, _) => None,
                }
            }
            "call_expression" => self.result_of(self.call(id)?),
            _ => None,
        }
    }

    /// What `db` means, unless the script gives it another database.
    pub fn first_database(&self) -> Option<String> {
        (!self.names.is_changed("db")).then(|| self.world.database.to_owned())
    }

    /// What a function gets that is called for each item of something.
    fn argument_of(&self, function: Id) -> Option<Type> {
        let arguments = self.tree.parent(function)?;
        if self.tree.kind(arguments) != "arguments" || self.argument(arguments, 0) != Some(function)
        {
            return None;
        }
        let call = self.call(self.tree.parent(arguments)?)?;
        let is_for_each = EACH_ITEM.contains(&call.method);
        self.type_of(call.object).item().filter(|_| is_for_each)
    }

    pub fn argument(&self, arguments: Id, position: usize) -> Option<Id> {
        self.tree.children(arguments).get(position).copied()
    }

    /// What a string holds, whatever is escaped in it.
    fn text(&self, id: Id) -> Option<String> {
        if let Some(plain) = self.tree.string(id) {
            return Some(plain.to_owned());
        }
        match from_shell_text(self.tree.source(id)) {
            Ok(Value::Text(text)) => Some(text),
            Ok(_) | Err(_) => None,
        }
    }

    /// The argument for a parameter, by the name that the method has for it.
    pub fn given(&self, call: Call<'_>, parameter: &str) -> Option<Id> {
        let mut methods = ScriptObject::Collection.methods();
        let method = methods.find(|method| method.name == call.method)?;
        let position = method.parameters.iter().position(|it| *it == parameter)?;
        self.argument(call.arguments, position)
    }

    fn result_of(&self, call: Call<'_>) -> Option<Type> {
        match self.type_of(call.object) {
            Type::Database(database) => self.of_database(database, call),
            Type::Collection { database, name } => self.of_collection((database, name), call),
            Type::Cursor(documents) => self.of_cursor(documents, call),
            Type::Value(part) => self.of_value(&part, call),
            Type::Unknown => None,
        }
    }

    fn of_database(&self, database: String, call: Call<'_>) -> Option<Type> {
        let name = || self.text(self.argument(call.arguments, 0)?);
        match call.method {
            "getCollection" => Some(Type::Collection {
                database,
                name: name()?,
            }),
            "getSiblingDB" => Some(Type::Database(name()?)),
            "aggregate" => Some(Type::Cursor(None)),
            _ => None,
        }
    }

    fn of_collection(&self, (database, name): (String, String), call: Call<'_>) -> Option<Type> {
        let documents = || self.world.documents((&database, &name));
        let document = |documents| Some(Type::Value(Part::of_document(documents)));
        match call.method {
            "getCollection" => {
                let inside = self.text(self.argument(call.arguments, 0)?)?;
                Some(Type::Collection {
                    name: format!("{name}.{inside}"),
                    database,
                })
            }
            "find" => Some(Type::Cursor(self.found(documents(), call))),
            "findOne" => document(self.found(documents(), call)),
            // Its options can ask for something else than the document
            method if FIND_AND_CHANGE.contains(&method) => {
                document(documents().filter(|_| self.given(call, "options").is_none()))
            }
            "distinct" => {
                let field = self.tree.string(self.given(call, "field")?)?;
                let Found::Part(part) = documents()?.find(field) else {
                    return None;
                };
                Some(Type::Value(Part::list_of(part.item())))
            }
            "aggregate" => {
                let pipeline = self.given(call, "pipeline");
                let documents = self.after_pipeline(pipeline?, documents());
                Some(Type::Cursor(documents))
            }
            _ => None,
        }
    }

    /// What `find` and `findOne` give, which depends on their projection.
    fn found(&self, documents: Documents, call: Call<'_>) -> Documents {
        let options = self.given(call, "options");
        let options_are_known = options.is_none_or(|options| {
            let options = self.literal(options);
            let fields = self.tree.children(options);
            let keys: Option<Vec<_>> = fields.iter().map(|field| self.tree.key(*field)).collect();
            self.tree.kind(options) == "object"
                && keys.is_some_and(|keys| !keys.contains(&"projection"))
        });
        let documents = documents.filter(|_| options_are_known);
        match self.given(call, "projection") {
            None => documents,
            Some(projection) => self.project(projection, documents),
        }
    }

    fn of_cursor(&self, documents: Documents, call: Call<'_>) -> Option<Type> {
        match call.method {
            "next" => Some(Type::Value(Part::of_document(documents))),
            "toArray" => Some(Type::Value(Part::list_of(Part::of_document(documents)))),
            "project" | "projection" => {
                let projection = self.argument(call.arguments, 0)?;
                Some(Type::Cursor(self.project(projection, documents)))
            }
            "map" => self.mapped(call),
            method if SAME_DOCUMENTS.contains(&method) => Some(Type::Cursor(documents)),
            _ => None,
        }
    }

    fn of_value(&self, part: &Part, call: Call<'_>) -> Option<Type> {
        let Holds::List(_) = part.holds else {
            return None;
        };
        match call.method {
            "map" => self.mapped(call),
            method if SAME_ITEMS.contains(&method) => Some(Type::Value(part.clone())),
            method if ONE_ITEM.contains(&method) => Some(Type::Value(part.item())),
            _ => None,
        }
    }

    /// Only of a function such as `user => user.plan`.
    fn mapped(&self, call: Call<'_>) -> Option<Type> {
        let function = self.argument(call.arguments, 0)?;
        let Type::Value(part) = self.type_of(self.tree.child(function, "body")?) else {
            return None;
        };
        Some(Type::Value(Part::list_of(part)))
    }

    /// The array or object that a name stands for, or this itself.
    pub fn literal(&self, id: Id) -> Id {
        match self.tree.kind(id) {
            "identifier" => match self.names.given(self.tree, id) {
                Some(Given::Value(value)) => value,
                Some(Given::ItemOf(_) | Given::ArgumentOf(_) | Given::Unknown) | None => id,
            },
            _ => id,
        }
    }
}

impl Type {
    fn member(&self, member: &str) -> Option<Self> {
        match self {
            Self::Database(_) if ScriptObject::Database.has(member) => None,
            Self::Collection { .. } if ScriptObject::Collection.has(member) => None,
            Self::Database(database) => Some(Self::Collection {
                database: database.clone(),
                name: member.to_owned(),
            }),
            Self::Collection { database, name } => Some(Self::Collection {
                database: database.clone(),
                name: format!("{name}.{member}"),
            }),
            Self::Value(part) => match &part.holds {
                Holds::Document(shape) => match shape.field(member) {
                    Found::Part(part) => Some(Self::Value(part)),
                    Found::Unknown | Found::Missing => None,
                },
                Holds::Unknown | Holds::Nothing | Holds::List(_) => None,
            },
            Self::Cursor(_) | Self::Unknown => None,
        }
    }

    fn item(&self) -> Option<Self> {
        match self {
            Self::Cursor(documents) => Some(Self::Value(Part::of_document(documents.clone()))),
            Self::Value(part) => match part.holds {
                Holds::List(_) => Some(Self::Value(part.item())),
                Holds::Unknown | Holds::Nothing | Holds::Document(_) => None,
            },
            Self::Unknown | Self::Database(_) | Self::Collection { .. } => None,
        }
    }
}
