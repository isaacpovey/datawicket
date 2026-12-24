use std::{collections::HashMap, time::Duration};

use datawicket_core::{
    operation::{Operation, Risk},
    value::Value,
};

/// Of operations that do the same to the same collection.
const SHOWN_OF_A_KIND: usize = 4;
/// Reading one document at a time more often than this is slower than one query for all of them.
const FEW_LOOKUPS: usize = 20;
const LOOKUP: &str = "findOne";
/// A script that writes in a loop can run any number of operations with 64 KiB of text each.
const KEPT_SOURCE_BYTES: usize = 16 * 1024 * 1024;

/// What a script asked of the database, in the order it did.
#[derive(Debug, Clone, PartialEq)]
pub struct Operations {
    all: Vec<Performed>,
    kinds: Vec<Kind>,
    /// By what the engine calls it and the object it is about.
    kind_of: HashMap<(String, Vec<String>), usize>,
    run: Run,
    source_room: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Run {
    Going,
    Ended,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Performed {
    /// The engine's number for it.
    index: usize,
    pub kind: usize,
    /// Among those of its kind, counted from zero.
    place: usize,
    /// `None` once the operations before it used up the room.
    pub source: Option<String>,
    pub risk: Risk,
    /// `None` while it runs. After the run it means that nobody knows what it did.
    pub done: Option<Done>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Done {
    pub affected: Option<u64>,
    pub took: Duration,
    /// How many values the script got.
    pub count: u64,
    /// How many of those can still be looked at.
    pub kept: u64,
    pub gave: Gave,
}

/// What one of the returned things is called.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Gave {
    Documents,
    Values,
}

/// Operations with the same method on the same collection.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Kind {
    method: String,
    target: String,
    /// The object with everything around it, such as its database.
    path: Vec<String>,
    count: usize,
    shown: Shown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Shown {
    TheFirst,
    Every,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Line {
    /// Its place among all operations.
    Operation(usize),
    /// The rest of a kind, in one line.
    More { kind: usize, count: usize },
}

impl Default for Operations {
    fn default() -> Self {
        Self {
            all: vec![],
            kinds: vec![],
            kind_of: HashMap::new(),
            run: Run::Going,
            source_room: KEPT_SOURCE_BYTES,
        }
    }
}

impl Gave {
    pub fn of(values: &[Value]) -> Self {
        match values.first() {
            None | Some(Value::Document(_)) => Self::Documents,
            Some(_) => Self::Values,
        }
    }
}

impl Operations {
    pub fn start(&mut self, index: usize, operation: Operation) {
        let object = operation.objects.into_iter().next();
        let kind = self.kind((operation.summary, object.map_or(vec![], |it| it.path)));
        let place = self.kinds[kind].count;
        self.kinds[kind].count += 1;
        let room = self.source_room.checked_sub(operation.source.len());
        self.source_room = room.unwrap_or(0);
        self.all.push(Performed {
            index,
            kind,
            place,
            source: room.map(|_| operation.source),
            risk: operation.risk,
            done: None,
        });
    }

    fn kind(&mut self, name: (String, Vec<String>)) -> usize {
        if let Some(kind) = self.kind_of.get(&name) {
            return *kind;
        }
        let (summary, path) = &name;
        let (method, target) = summary.split_once(' ').unwrap_or((summary, ""));
        self.kinds.push(Kind {
            method: method.to_owned(),
            target: target.to_owned(),
            path: path.clone(),
            count: 0,
            shown: Shown::TheFirst,
        });
        let kind = self.kinds.len() - 1;
        self.kind_of.insert(name, kind);
        kind
    }

    /// Gives the operation's place among all of them.
    pub fn finish(&mut self, index: usize, done: Done) -> Option<usize> {
        // They start in order, and most end soon after.
        let place = self.all.iter().rposition(|it| it.index == index)?;
        self.all[place].done = Some(done);
        Some(place)
    }

    /// Whatever has not said that it is done never will.
    pub fn end(&mut self) {
        self.run = Run::Ended;
    }

    pub fn has_ended(&self) -> bool {
        self.run == Run::Ended
    }

    pub fn get(&self, place: usize) -> Option<&Performed> {
        self.all.get(place)
    }

    pub fn method(&self, kind: usize) -> Option<&str> {
        Some(&self.kinds.get(kind)?.method)
    }

    /// With its database only when another one has a collection of that name in the list.
    pub fn target(&self, kind: usize) -> Option<String> {
        let kind = self.kinds.get(kind)?;
        let is_shared = self
            .kinds
            .iter()
            .any(|it| it.target == kind.target && it.path != kind.path);
        Some(match is_shared {
            true => kind.path.join("."),
            false => kind.target.clone(),
        })
    }

    pub fn is_empty(&self) -> bool {
        self.all.is_empty()
    }

    pub fn show_every(&mut self, kind: usize) {
        if let Some(kind) = self.kinds.get_mut(kind) {
            kind.shown = Shown::Every;
        }
    }

    pub fn reads(&self) -> usize {
        self.all.iter().filter(|it| it.risk == Risk::Read).count()
    }

    pub fn writes(&self) -> usize {
        self.all.len() - self.reads()
    }

    /// The first few of each kind and a line for the others. One that may have written something
    /// without saying so always has a line of its own.
    pub fn lines(&self) -> Vec<Line> {
        let mut hidden = vec![0; self.kinds.len()];
        for operation in &self.all {
            hidden[operation.kind] += usize::from(self.is_hidden(operation));
        }
        let lines = self.all.iter().enumerate().filter_map(|(place, it)| {
            let count = hidden[it.kind];
            match (self.is_hidden(it), count) {
                // The line that counts one would take as much room as the operation.
                (false, _) | (true, 1) => Some(Line::Operation(place)),
                (true, _) => {
                    let is_first = std::mem::take(&mut hidden[it.kind]) > 0;
                    is_first.then_some(Line::More {
                        kind: it.kind,
                        count,
                    })
                }
            }
        });
        lines.collect()
    }

    fn is_hidden(&self, operation: &Performed) -> bool {
        let is_unknown = self.has_ended() && operation.done.is_none();
        match self.kinds[operation.kind].shown {
            Shown::Every => false,
            Shown::TheFirst => operation.place >= SHOWN_OF_A_KIND && !is_unknown,
        }
    }

    /// The collection that is read one document at a time, and how often.
    pub fn repeated_lookups(&self) -> Option<(String, usize)> {
        let kinds = self.kinds.iter().enumerate();
        let lookups = kinds.filter(|(_, kind)| kind.method == LOOKUP);
        let (place, most) = lookups.max_by_key(|(_, kind)| kind.count)?;
        (most.count > FEW_LOOKUPS).then_some((self.target(place)?, most.count))
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use datawicket_core::catalog::{ObjectKind, ObjectRef};

    use super::*;

    fn operation(summary: &str) -> Operation {
        let is_read = summary.starts_with("find");
        Operation {
            summary: summary.to_owned(),
            source: String::new(),
            risk: if is_read { Risk::Read } else { Risk::Change },
            objects: vec![],
            traits: BTreeSet::new(),
        }
    }

    const DONE: Done = Done {
        affected: None,
        took: Duration::ZERO,
        count: 1,
        kept: 1,
        gave: Gave::Documents,
    };

    fn started(summaries: &[&str]) -> Operations {
        let mut operations = Operations::default();
        for (index, summary) in summaries.iter().enumerate() {
            operations.start(index, operation(summary));
        }
        operations
    }

    fn ran(summaries: &[&str]) -> Operations {
        let mut operations = started(summaries);
        for index in 0..summaries.len() {
            operations.finish(index, DONE);
        }
        operations.end();
        operations
    }

    fn more(kind: usize, count: usize) -> Line {
        Line::More { kind, count }
    }

    #[test]
    fn repeats_are_counted_in_one_line() {
        let mut summaries = vec!["find carts"];
        summaries.extend(["findOne users"; 50]);
        let operations = ran(&summaries);
        assert_eq!(
            operations.lines(),
            [
                Line::Operation(0),
                Line::Operation(1),
                Line::Operation(2),
                Line::Operation(3),
                Line::Operation(4),
                more(1, 46),
            ]
        );
        assert_eq!((operations.reads(), operations.writes()), (51, 0));
        assert_eq!(operations.method(1), Some("findOne"));
        assert_eq!(operations.target(1).as_deref(), Some("users"));
    }

    #[test]
    fn kinds_that_take_turns_are_counted_apart() {
        let operations = ran(&["findOne users", "updateOne carts"].repeat(6));
        let first = (0..8).map(Line::Operation);
        let expected: Vec<_> = first.chain([more(0, 2), more(1, 2)]).collect();
        assert_eq!(operations.lines(), expected);
        assert_eq!((operations.reads(), operations.writes()), (6, 6));
    }

    #[test]
    fn one_more_is_shown_instead_of_counted() {
        for (count, lines) in [(4, 4), (5, 5), (6, 5)] {
            let operations = ran(&vec!["findOne users"; count]);
            assert_eq!(operations.lines().len(), lines, "{count}");
        }
    }

    #[test]
    fn every_operation_of_a_kind_can_be_shown() {
        let mut operations = ran(&["findOne users"; 9]);
        operations.show_every(0);
        let every: Vec<_> = (0..9).map(Line::Operation).collect();
        assert_eq!(operations.lines(), every);
    }

    #[test]
    fn an_operation_that_never_ended_is_not_hidden_among_the_others() {
        let mut operations = started(&["updateOne carts"; 9]);
        for index in (0..9).filter(|index| *index != 7) {
            operations.finish(index, DONE);
        }
        assert_eq!(operations.lines().last(), Some(&more(0, 5)));
        operations.end();
        assert_eq!(operations.lines()[4..], [more(0, 4), Line::Operation(7)]);
    }

    #[test]
    fn only_many_lookups_in_one_collection_are_worth_a_hint() {
        for (summary, count, expected) in [
            ("findOne users", 20, None),
            ("findOne users", 21, Some(("users".to_owned(), 21))),
            ("find users", 50, None),
        ] {
            let operations = ran(&vec![summary; count]);
            assert_eq!(operations.repeated_lookups(), expected);
        }
        let apart = ran(&["findOne users", "findOne carts"].repeat(20));
        assert_eq!(apart.repeated_lookups(), None);
    }

    #[test]
    fn collections_of_the_same_name_in_two_databases_are_two() {
        let mut operations = Operations::default();
        for index in 0..40 {
            let database = if index % 2 == 0 { "activity" } else { "shop" };
            let users = ObjectRef {
                kind: ObjectKind::Collection,
                path: vec![database.to_owned(), "users".to_owned()],
            };
            let found = Operation {
                objects: vec![users],
                ..operation("findOne users")
            };
            operations.start(index, found);
            operations.finish(index, DONE);
        }
        assert_eq!(operations.repeated_lookups(), None);
        assert_eq!(operations.lines().len(), 10);
        let names = [0, 1].map(|kind| operations.target(kind).unwrap());
        assert_eq!(names, ["activity.users", "shop.users"]);
    }

    #[test]
    fn names_with_spaces_and_none_at_all_are_kept() {
        let operations = ran(&["find old carts", "dropDatabase"]);
        for (kind, method, target) in [(0, "find", "old carts"), (1, "dropDatabase", "")] {
            assert_eq!(operations.method(kind), Some(method));
            assert_eq!(operations.target(kind).as_deref(), Some(target));
        }
    }

    #[test]
    fn the_text_of_all_operations_together_is_limited() {
        let mut operations = Operations::default();
        for (index, length) in [KEPT_SOURCE_BYTES, 1].into_iter().enumerate() {
            let source = "a".repeat(length);
            let written = Operation {
                source,
                ..operation("insertMany carts")
            };
            operations.start(index, written);
        }
        let is_kept = |place| operations.get(place).unwrap().source.is_some();
        assert_eq!([0, 1].map(is_kept), [true, false]);
    }
}
