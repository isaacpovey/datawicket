use std::collections::HashMap;

use datawicket_core::catalog::{
    CompletionData, CompletionObject, FunctionSignature, ObjectKind, ObjectRef, Relation,
};

/// Everything that can be named on one connection, ready to be searched.
#[derive(Default)]
pub struct Catalog {
    pub tables: Vec<Table>,
    /// By name without a schema. The first is the one that needs none.
    by_name: HashMap<String, Vec<usize>>,
    pub relations: Vec<Relation>,
    pub functions: Vec<Function>,
}

/// A table, or anything else with columns.
pub struct Table {
    pub object: CompletionObject,
    /// The schema and the name, or the name alone where the server finds it.
    pub names: Vec<String>,
}

pub struct Function {
    /// With quotes and a schema where it needs them.
    pub name: String,
    pub signatures: Vec<FunctionSignature>,
}

impl Table {
    pub fn schema(&self) -> Option<&str> {
        let [.., schema, _] = self.object.object.path.as_slice() else {
            return None;
        };
        Some(schema)
    }

    pub fn kind(&self) -> &'static str {
        match self.object.object.kind {
            ObjectKind::View => "view",
            ObjectKind::MaterializedView => "materialized view",
            ObjectKind::Table
            | ObjectKind::Collection
            | ObjectKind::Database
            | ObjectKind::Schema
            | ObjectKind::Function
            | ObjectKind::Type => "table",
        }
    }

    pub fn name(&self) -> &str {
        self.names.last().map_or("", String::as_str)
    }
}

impl Catalog {
    pub fn new(found: CompletionData) -> Self {
        let place = |object: &ObjectRef| {
            let [.., schema, _] = object.path.as_slice() else {
                return None;
            };
            found.search_path.iter().position(|it| it == schema)
        };
        let mut by_name = HashMap::<String, Vec<usize>>::new();
        for (position, object) in found.objects.iter().enumerate() {
            if let Some(name) = object.object.path.last() {
                by_name.entry(name.clone()).or_default().push(position);
            }
        }
        for same_name in by_name.values_mut() {
            let place = |position: &usize| place(&found.objects[*position].object);
            same_name.sort_by_key(|position| (place(position).is_none(), place(position)));
        }
        let is_found_alone = |position: usize, object: &ObjectRef| {
            let first = object.path.last().and_then(|name| by_name.get(name));
            place(object).is_some() && first.is_some_and(|it| it[0] == position)
        };
        let names: Vec<_> = found
            .objects
            .iter()
            .enumerate()
            .map(|(position, object)| {
                let path = &object.object.path;
                let parts = if is_found_alone(position, &object.object) {
                    1
                } else {
                    2
                };
                path[path.len().saturating_sub(parts)..].to_vec()
            })
            .collect();
        Self {
            tables: found
                .objects
                .into_iter()
                .zip(names)
                .map(|(object, names)| Table { object, names })
                .collect(),
            by_name,
            relations: found.relations,
            functions: by_function(found.functions),
        }
    }

    /// `["orders"]`, `["public", "orders"]` or `["shop", "public", "orders"]`. Without a schema
    /// only where the server finds it too.
    pub fn find(&self, path: &[impl AsRef<str>]) -> Option<&Table> {
        let name = path.last()?.as_ref();
        self.by_name
            .get(name)?
            .iter()
            .map(|position| &self.tables[*position])
            .find(|table| {
                let whole = &table.object.object.path;
                let same = whole.iter().rev().zip(path.iter().rev());
                (table.names.len()..=whole.len()).contains(&path.len())
                    && same.into_iter().all(|(one, other)| one == other.as_ref())
            })
    }

    pub fn function(&self, name: &str) -> Option<&Function> {
        self.functions.iter().find(|function| function.name == name)
    }
}

/// The ones with the same name take different arguments.
fn by_function(signatures: Vec<FunctionSignature>) -> Vec<Function> {
    let mut functions: Vec<Function> = Vec::new();
    let mut places = HashMap::<String, usize>::new();
    for signature in signatures {
        let place = *places
            .entry(signature.name.clone())
            .or_insert(functions.len());
        match functions.get_mut(place) {
            Some(function) => function.signatures.push(signature),
            None => functions.push(Function {
                name: signature.name.clone(),
                signatures: vec![signature],
            }),
        }
    }
    functions
}
