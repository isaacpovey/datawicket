//! Which fields the documents have after each stage of a pipeline.

use std::{collections::HashMap, rc::Rc, sync::Arc};

use super::{
    reader::{Documents, Reader, Type},
    shape::{Found, Holds, Part, Shape},
    tree::Id,
};

/// Every stage can make a copy of all fields.
const MOST_STAGES: usize = 200;
/// How deep expressions are followed.
const DEEPEST_EXPRESSION: usize = 20;

impl Reader<'_> {
    pub fn after_pipeline(&self, pipeline: Id, documents: Documents) -> Documents {
        self.deeper(|| self.follow_pipeline(self.literal(pipeline), documents))?
    }

    fn follow_pipeline(&self, pipeline: Id, mut documents: Documents) -> Documents {
        if self.tree.kind(pipeline) != "array" {
            return None;
        }
        let stages = self.tree.children(pipeline);
        if stages.len() > MOST_STAGES {
            return None;
        }
        let mut before = HashMap::new();
        for stage in stages {
            if !self.takes_step() {
                return None;
            }
            before.insert(*stage, documents.clone());
            documents = self.after_stage(*stage, documents);
        }
        self.stages.borrow_mut().insert(pipeline, Rc::new(before));
        documents
    }

    /// The documents that go into one stage of a pipeline.
    pub fn before_stage(&self, (pipeline, stage): (Id, Id), documents: Documents) -> Documents {
        let known = self.stages.borrow().get(&pipeline).cloned();
        let before = known.or_else(|| {
            self.after_pipeline(pipeline, documents);
            self.stages.borrow().get(&pipeline).cloned()
        });
        before?.get(&stage).cloned().flatten()
    }

    fn after_stage(&self, stage: Id, documents: Documents) -> Documents {
        let stage = self.literal(stage);
        let [field] = self.tree.children(stage) else {
            return None;
        };
        let name = self.tree.key(*field)?;
        let given = self.tree.child(*field, "value")?;
        match name {
            "$match" | "$sort" | "$limit" | "$skip" | "$sample" => documents,
            "$project" => self.project(given, documents),
            "$addFields" | "$set" => self.add_fields(given, &documents),
            "$unset" => self.unset(given, documents),
            "$group" => self.group(given, &documents),
            "$unwind" => self.unwind(given, documents),
            "$lookup" => self.look_up(given, &documents),
            "$replaceRoot" => self.replace(self.tree.value(given, "newRoot")?, &documents),
            "$replaceWith" => self.replace(given, &documents),
            "$count" => {
                let mut shape = next(&documents);
                shape.set(self.tree.string(given)?, Part::of_type("int"));
                Some(Arc::new(shape))
            }
            "$sortByCount" => {
                let mut shape = next(&documents);
                shape.set("_id", self.part_of(given, &documents));
                shape.set("count", Part::of_type("int"));
                Some(Arc::new(shape))
            }
            "$facet" => self.facet(given, &documents),
            _ => None,
        }
    }

    /// Its names and values. `None` when some of them are only known once it runs.
    pub fn fields(&self, object: Id) -> Option<Vec<(&str, Id)>> {
        let object = self.literal(object);
        if self.tree.kind(object) != "object" {
            return None;
        }
        let fields = self.tree.children(object).iter();
        fields
            .map(|field| Some((self.tree.key(*field)?, self.tree.child(*field, "value")?)))
            .collect()
    }

    /// Whether a projection has or leaves out what it gives this value. `None` for something new.
    pub fn takes(&self, value: Id) -> Option<bool> {
        match self.tree.source(value) {
            "true" => Some(true),
            "false" => Some(false),
            number => number.parse().ok().map(|number: f64| number.abs() > 0.),
        }
    }

    /// For a `$project`, and for the projection of a `find`.
    pub fn project(&self, projection: Id, documents: Documents) -> Documents {
        let fields = self.projected((String::new(), projection))?;
        let is_left_out = |value: Id| self.takes(value) == Some(false);
        let mut left_out = fields.iter().filter(|(_, value)| is_left_out(*value));
        // `_id` can be left out of either kind
        let leaves_out = match fields.iter().find(|(path, _)| path != "_id") {
            Some((_, value)) => is_left_out(*value),
            None => fields.is_empty() || left_out.clone().next().is_some(),
        };
        if leaves_out {
            let mut shape = Shape::clone(&*documents?);
            left_out.for_each(|(path, _)| shape.remove(path));
            return Some(Arc::new(shape));
        }
        let mut shape = next(&documents);
        if left_out.all(|(path, _)| path != "_id") {
            shape.copy("_id", documents.as_deref());
        }
        for (path, value) in &fields {
            match self.takes(*value) {
                Some(false) => {}
                Some(true) => shape.copy(path, documents.as_deref()),
                None => shape.set(path, self.part_of(*value, &documents)),
            }
        }
        Some(Arc::new(shape))
    }

    /// The paths in a projection with what each is given, also those in an object inside it.
    /// `None` when some are only known once it runs, or when there are too many.
    fn projected(&self, (above, object): (String, Id)) -> Option<Vec<(String, Id)>> {
        let mut projected = vec![];
        for (name, value) in self.fields(object)? {
            if !self.takes_step() {
                return None;
            }
            let path = match above.is_empty() {
                true => name.to_owned(),
                false => format!("{above}.{name}"),
            };
            let inside = self.fields(value).filter(|fields| {
                !fields.iter().any(|(name, _)| is_operator(name))
                    && path.split('.').count() < DEEPEST_EXPRESSION
            });
            match inside {
                Some(_) => projected.extend(self.projected((path, value))?),
                None => projected.push((path, self.literal(value))),
            }
        }
        Some(projected)
    }

    fn add_fields(&self, given: Id, documents: &Documents) -> Documents {
        let mut shape = known(documents);
        for (name, value) in self.fields(given)? {
            shape.set(name, self.part_of(value, documents));
        }
        Some(Arc::new(shape))
    }

    fn unset(&self, given: Id, documents: Documents) -> Documents {
        let given = self.literal(given);
        let names = match self.tree.kind(given) {
            "array" => self.tree.children(given),
            _ => &[given],
        };
        let mut shape = Shape::clone(&*documents?);
        for name in names {
            shape.remove(self.tree.string(*name)?);
        }
        Some(Arc::new(shape))
    }

    fn group(&self, given: Id, documents: &Documents) -> Documents {
        let mut shape = next(documents);
        for (name, value) in self.fields(given)? {
            let part = match name {
                "_id" => self.part_of(value, documents),
                _ => self.accumulated(value, documents),
            };
            shape.set(name, part);
        }
        Some(Arc::new(shape))
    }

    fn accumulated(&self, value: Id, documents: &Documents) -> Part {
        let fields = self.fields(value).unwrap_or_default();
        let [(operator, given)] = fields.as_slice() else {
            return Part::default();
        };
        let part = || self.part_of(*given, documents);
        match *operator {
            "$first" | "$last" | "$min" | "$max" => part(),
            "$push" | "$addToSet" => Part::list_of(part()),
            "$count" => Part::of_type("int"),
            "$sum" if part().types == "int" => part(),
            "$sum" | "$avg" | "$stdDevPop" | "$stdDevSamp" => Part::of_type("number"),
            _ => Part::default(),
        }
    }

    fn unwind(&self, given: Id, documents: Documents) -> Documents {
        let given = self.literal(given);
        let (path, index) = match self.tree.kind(given) {
            "object" => (
                self.tree.value(given, "path")?,
                self.tree.value(given, "includeArrayIndex"),
            ),
            _ => (given, None),
        };
        let path = self.tree.string(path)?.strip_prefix('$')?;
        let mut shape = Shape::clone(&*documents?);
        if let Found::Part(part) = shape.find(path) {
            shape.set(path, part.item());
        }
        if let Some(index) = index {
            shape.set(self.tree.string(index)?, Part::of_type("long"));
        }
        Some(Arc::new(shape))
    }

    fn look_up(&self, given: Id, documents: &Documents) -> Documents {
        let given = self.literal(given);
        let name = self.tree.string(self.tree.value(given, "as")?)?;
        let found = self.looked_up(given);
        let found = match self.tree.value(given, "pipeline") {
            Some(pipeline) => self.after_pipeline(pipeline, found),
            None => found,
        };
        let mut shape = known(documents);
        shape.set(name, Part::list_of(Part::of_document(found)));
        Some(Arc::new(shape))
    }

    /// The documents that a `$lookup` looks through.
    pub fn looked_up(&self, lookup: Id) -> Documents {
        let from = self.tree.string(self.tree.value(lookup, "from")?)?;
        let database = self.database_around(lookup)?;
        self.world.documents((&database, from))
    }

    /// The database of the collection whose pipeline this is in.
    pub fn database_around(&self, id: Id) -> Option<String> {
        let mut ancestors = self.tree.ancestors(id);
        let call = ancestors.find(|it| self.tree.kind(*it) == "call_expression");
        match call.and_then(|call| self.call(call)) {
            Some(call) => match self.type_of(call.object) {
                Type::Database(database) | Type::Collection { database, .. } => Some(database),
                Type::Cursor(_) | Type::Value(_) | Type::Unknown => None,
            },
            None => self.first_database(),
        }
    }

    fn replace(&self, given: Id, documents: &Documents) -> Documents {
        match self.part_of(given, documents).holds {
            Holds::Document(shape) => Some(shape),
            Holds::Unknown | Holds::Nothing | Holds::List(_) => None,
        }
    }

    fn facet(&self, given: Id, documents: &Documents) -> Documents {
        let mut shape = next(documents);
        for (name, pipeline) in self.fields(given)? {
            let found = self.after_pipeline(pipeline, documents.clone());
            shape.set(name, Part::list_of(Part::of_document(found)));
        }
        Some(Arc::new(shape))
    }

    /// What an expression in a pipeline gives.
    fn part_of(&self, expression: Id, documents: &Documents) -> Part {
        self.part_within(expression, (documents, DEEPEST_EXPRESSION))
    }

    fn part_within(&self, expression: Id, (documents, depth): (&Documents, usize)) -> Part {
        let expression = self.literal(expression);
        let depth = depth.checked_sub(1).filter(|_| self.takes_step());
        let Some(depth) = depth else {
            return Part::default();
        };
        if let Some(text) = self.tree.string(expression) {
            return match text.strip_prefix('$') {
                None => Part::of_type("string"),
                Some("$ROOT") => Part::of_document(documents.clone()),
                Some(path) if path.starts_with('$') => Part::default(),
                Some(path) => part_at(path, documents),
            };
        }
        match self.tree.kind(expression) {
            "number" if self.tree.source(expression).contains('.') => Part::of_type("double"),
            "number" => Part::of_type("int"),
            "true" | "false" => Part::of_type("bool"),
            "object" => self.object_part(expression, (documents, depth)),
            _ => Part::default(),
        }
    }

    fn object_part(&self, object: Id, (documents, depth): (&Documents, usize)) -> Part {
        let Some(fields) = self.fields(object) else {
            return Part::default();
        };
        if fields.iter().any(|(name, _)| is_operator(name)) {
            return Part::default();
        }
        let mut shape = next(documents);
        for (name, value) in fields {
            shape.set(name, self.part_within(value, (documents, depth)));
        }
        Part::of_document(Some(Arc::new(shape)))
    }
}

fn is_operator(name: &str) -> bool {
    name.starts_with('$')
}

/// What a stage can add a field to, also when that field is all that is known.
fn known(documents: &Documents) -> Shape {
    documents
        .as_deref()
        .map_or_else(Shape::unknown, Shape::clone)
}

fn next(documents: &Documents) -> Shape {
    documents
        .as_ref()
        .map_or_else(Shape::unknown, |it| it.next())
}

fn part_at(path: &str, documents: &Documents) -> Part {
    let Some(documents) = documents else {
        return Part::default();
    };
    let is_list = |path: &str| match documents.find(path) {
        Found::Part(part) => matches!(part.holds, Holds::List(_)),
        Found::Unknown | Found::Missing => false,
    };
    let mut above = path.match_indices('.').map(|(dot, _)| &path[..dot]);
    match documents.find(path) {
        Found::Part(part) if above.any(is_list) => Part::list_of(part.anywhere()),
        Found::Part(part) => part.anywhere(),
        Found::Unknown | Found::Missing => Part::default(),
    }
}
