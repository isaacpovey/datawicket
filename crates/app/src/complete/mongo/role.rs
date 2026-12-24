//! What each part of an argument is for, such as a filter or a stage of a pipeline.

use std::sync::Arc;

use datawicket_mongo::{Method, ScriptObject};

use super::{
    reader::{Call, Documents, Reader, Type},
    shape::{Found, Holds, Part, Shape},
    tree::Id,
};

/// What an object, an array or a value is for. An object has the role that its keys are for.
#[derive(Debug, Clone, PartialEq)]
pub enum Role {
    /// Nothing that is known here.
    Other,
    /// `{ status: "open" }`
    Filter(Documents),
    /// The same about the documents in an array.
    ItemFilter(Documents),
    /// `{ $gt: 5 }`, about one field.
    Condition(Part),
    /// Something that a field can hold.
    Value(Part),
    /// `{ $set: … }`
    Update(Documents),
    /// `{ status: "open" }` in a `$set`.
    Change(Documents, Change),
    /// What is added to an array, or `{ $each: … }`.
    Added(Part),
    Pipeline(Documents),
    /// `{ $match: … }`
    Stage(Documents),
    /// `{ $set: … }` in the pipeline of an update.
    UpdateStage(Documents),
    /// `{ total: -1 }`
    Sort(Documents),
    /// The keys of a new index, which can be for fields that come later.
    IndexKeys(Documents),
    /// `{ total: 1, tier: "$user.plan.tier" }`
    Projection(Documents),
    /// `{ tier: "$user.plan.tier" }`, which can be new fields.
    Computed(Documents),
    Group(Documents),
    /// `{ $sum: "$total" }`
    Accumulator(Documents),
    /// `"$total"` or `{ $multiply: … }`
    Expression(Documents),
    /// `"$items"`, or an object that says more.
    Unwind(Documents),
    /// `"$items"`
    Path(Documents),
    /// With the collection that is looked through.
    Lookup(Documents, Documents),
    Facet(Documents),
    ReplaceRoot(Documents),
    /// `"total"`
    FieldName(Documents),
    /// The options of a method.
    Options(Documents),
    CollectionName,
    DatabaseName,
}

/// What an update does with the value it has for a field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change {
    /// The field gets it.
    Set,
    /// It goes into the array.
    Add,
    /// What it describes goes from the array.
    Pull,
    Other,
}

impl Reader<'_> {
    /// The role of a part of a call, or [`Role::Other`].
    pub fn role(&self, id: Id) -> Role {
        let mut chain = vec![id];
        for above in self.tree.ancestors(id) {
            if self.tree.kind(above) == "arguments" {
                return self.role_in(above, &chain);
            }
            chain.push(above);
        }
        Role::Other
    }

    /// `chain` goes from the inside to an argument.
    fn role_in(&self, arguments: Id, chain: &[Id]) -> Role {
        let mut chain = chain.iter().rev();
        let call = self.tree.parent(arguments).and_then(|call| self.call(call));
        let (Some(call), Some(argument)) = (call, chain.next()) else {
            return Role::Other;
        };
        let arguments = self.tree.children(arguments);
        let position = arguments.iter().position(|it| it == argument);
        let role = position.map_or(Role::Other, |position| self.argument_role(call, position));
        let steps = chain.scan(*argument, |above, id| {
            Some((std::mem::replace(above, *id), *id))
        });
        steps.fold(role, |role, (above, id)| self.inside(role, (above, id)))
    }

    /// The role of an argument, from where it is among the others.
    pub fn argument_role(&self, call: Call<'_>, position: usize) -> Role {
        let (object, documents) = match self.type_of(call.object) {
            Type::Database(_) => (ScriptObject::Database, None),
            Type::Collection { database, name } => (
                ScriptObject::Collection,
                self.world.documents((&database, &name)),
            ),
            Type::Cursor(documents) => (ScriptObject::Cursor, documents),
            Type::Value(_) | Type::Unknown => return Role::Other,
        };
        let method = object.methods().find(|it| it.name == call.method);
        let parameter = method.and_then(|method| Some((method, *method.parameters.get(position)?)));
        parameter.map_or(Role::Other, |parameter| {
            role_of((object, parameter), documents)
        })
    }

    /// The role of something directly inside something else.
    pub fn inside(&self, role: Role, (above, id): (Id, Id)) -> Role {
        match self.tree.kind(above) {
            "object" => match self.tree.kind(id) {
                "spread_element" | "method_definition" => Role::Other,
                _ => role,
            },
            "pair" if self.tree.is_child(id, "key") => role,
            "pair" => match self.tree.key(above) {
                Some(name) => self.under(role, (name, above)),
                None => Role::Other,
            },
            "array" => self.item(role, (above, id)),
            "parenthesized_expression" => role,
            "ternary_expression" if !self.tree.is_child(id, "condition") => role,
            _ => Role::Other,
        }
    }

    fn item(&self, role: Role, (array, item): (Id, Id)) -> Role {
        match role {
            Role::Pipeline(documents) => Role::Stage(self.before_stage((array, item), documents)),
            Role::Update(documents) => {
                Role::UpdateStage(self.before_stage((array, item), documents))
            }
            Role::Filter(_)
            | Role::ItemFilter(_)
            | Role::Condition(_)
            | Role::Value(_)
            | Role::Expression(_)
            | Role::FieldName(_)
            | Role::IndexKeys(_) => role,
            Role::Other
            | Role::Change(..)
            | Role::Added(_)
            | Role::Stage(_)
            | Role::UpdateStage(_)
            | Role::Sort(_)
            | Role::Projection(_)
            | Role::Computed(_)
            | Role::Group(_)
            | Role::Accumulator(_)
            | Role::Unwind(_)
            | Role::Path(_)
            | Role::Lookup(..)
            | Role::Facet(_)
            | Role::ReplaceRoot(_)
            | Role::Options(_)
            | Role::CollectionName
            | Role::DatabaseName => Role::Other,
        }
    }

    /// The role of a value, from its name and the role of the object it is in.
    fn under(&self, role: Role, (name, pair): (&str, Id)) -> Role {
        match role {
            Role::ItemFilter(documents) if matches!(name, "$and" | "$or" | "$nor") => {
                Role::ItemFilter(documents)
            }
            Role::Filter(documents) | Role::ItemFilter(documents) => in_filter(name, documents),
            Role::Condition(part) => in_condition(name, part),
            Role::Value(part) => Role::Value(part_of(&part, name)),
            Role::Update(documents) => Role::Change(documents, change(name)),
            Role::Change(documents, change) => changed(change, part_at(&documents, name)),
            Role::Added(part) if name == "$each" => Role::Value(part),
            Role::Stage(documents) | Role::UpdateStage(documents) => {
                self.in_stage((name, pair), documents)
            }
            Role::Projection(documents) | Role::Computed(documents) => Role::Expression(documents),
            Role::Group(documents) if name == "_id" => Role::Expression(documents),
            Role::Group(documents) => Role::Accumulator(documents),
            Role::Expression(_) if name == "$literal" => Role::Other,
            Role::Accumulator(documents) | Role::Expression(documents) => {
                Role::Expression(documents)
            }
            Role::Unwind(documents) if name == "path" => Role::Path(documents),
            Role::Lookup(documents, others) => match name {
                "from" => Role::CollectionName,
                "localField" => Role::FieldName(documents),
                "foreignField" => Role::FieldName(others),
                "let" => Role::Computed(documents),
                "pipeline" => Role::Pipeline(others),
                _ => Role::Other,
            },
            Role::Facet(documents) => Role::Pipeline(documents),
            Role::ReplaceRoot(documents) if name == "newRoot" => Role::Expression(documents),
            Role::Options(documents) => match name {
                "projection" => Role::Projection(documents),
                "sort" => Role::Sort(documents),
                _ => Role::Other,
            },
            Role::Added(_)
            | Role::Unwind(_)
            | Role::ReplaceRoot(_)
            | Role::Other
            | Role::Pipeline(_)
            | Role::Sort(_)
            | Role::IndexKeys(_)
            | Role::Path(_)
            | Role::FieldName(_)
            | Role::CollectionName
            | Role::DatabaseName => Role::Other,
        }
    }

    fn in_stage(&self, (name, pair): (&str, Id), documents: Documents) -> Role {
        match name {
            "$match" => Role::Filter(documents),
            "$project" => Role::Projection(documents),
            "$addFields" | "$set" => Role::Computed(documents),
            "$unset" => Role::FieldName(documents),
            "$group" => Role::Group(documents),
            "$sort" => Role::Sort(documents),
            "$unwind" => Role::Unwind(documents),
            "$lookup" => {
                let lookup = self.tree.child(pair, "value");
                let others = lookup.and_then(|lookup| self.looked_up(lookup));
                Role::Lookup(documents, others)
            }
            "$facet" => Role::Facet(documents),
            "$replaceRoot" => Role::ReplaceRoot(documents),
            "$replaceWith" | "$sortByCount" | "$redact" => Role::Expression(documents),
            "$unionWith" | "$out" | "$merge" => Role::CollectionName,
            _ => Role::Other,
        }
    }
}

/// From the name that a method has for its parameter, so that a new method needs nothing here.
fn role_of(
    (object, (method, parameter)): (ScriptObject, (&Method, &str)),
    documents: Documents,
) -> Role {
    match (parameter, object) {
        ("filter", _) => Role::Filter(documents),
        ("update", _) => Role::Update(documents),
        ("pipeline", _) => Role::Pipeline(documents),
        ("projection", _) => Role::Projection(documents),
        ("sort" | "hint", _) => Role::Sort(documents),
        ("keys", _) => Role::IndexKeys(documents),
        ("field", _) => Role::FieldName(documents),
        ("document" | "documents" | "replacement", _) => {
            Role::Value(Part::list_of(Part::of_document(documents)))
        }
        ("options", _) => Role::Options(documents),
        ("name", ScriptObject::Database) if method.name == "getSiblingDB" => Role::DatabaseName,
        ("name", ScriptObject::Database) if method.name == "getCollection" => Role::CollectionName,
        _ => Role::Other,
    }
}

fn in_filter(name: &str, documents: Documents) -> Role {
    match name {
        "$and" | "$or" | "$nor" => Role::Filter(documents),
        "$expr" => Role::Expression(documents),
        _ if name.starts_with('$') => Role::Other,
        _ => Role::Condition(part_at(&documents, name)),
    }
}

fn in_condition(name: &str, part: Part) -> Role {
    match name {
        "$not" => Role::Condition(part),
        "$elemMatch" => match documents_in(&part) {
            Some(shape) => Role::ItemFilter(Some(shape)),
            None => Role::Condition(part),
        },
        "$eq" | "$ne" | "$gt" | "$gte" | "$lt" | "$lte" | "$in" | "$nin" | "$all" => {
            Role::Value(part)
        }
        _ if name.starts_with('$') => Role::Other,
        _ => Role::Value(part_of(&part, name)),
    }
}

fn change(operator: &str) -> Change {
    match operator {
        "$set" | "$setOnInsert" | "$min" | "$max" => Change::Set,
        "$push" | "$addToSet" => Change::Add,
        "$pull" => Change::Pull,
        _ => Change::Other,
    }
}

fn changed(change: Change, part: Part) -> Role {
    match change {
        Change::Set => Role::Value(part),
        Change::Add => Role::Added(part.item()),
        Change::Pull => match documents_in(&part) {
            Some(shape) => Role::ItemFilter(Some(shape)),
            None => Role::Condition(part.item()),
        },
        Change::Other => Role::Other,
    }
}

fn part_at(documents: &Documents, path: &str) -> Part {
    let found = documents.as_ref().map(|documents| documents.find(path));
    known(found)
}

fn part_of(part: &Part, name: &str) -> Part {
    known(documents_in(part).map(|shape| shape.field(name)))
}

fn known(found: Option<Found>) -> Part {
    match found {
        Some(Found::Part(part)) => part,
        Some(Found::Unknown | Found::Missing) | None => Part::default(),
    }
}

/// The documents that a value is, or that are in it.
pub fn documents_in(part: &Part) -> Option<Arc<Shape>> {
    match part.item().holds {
        Holds::Document(shape) => Some(shape),
        Holds::Unknown | Holds::Nothing | Holds::List(_) => None,
    }
}
