use std::{collections::HashMap, ops::Range, panic::resume_unwind, thread};

use datawicket_core::catalog::{ObjectKind, ObjectRef};
use datawicket_store::SavedObject;

use super::ranking::{AlsoIn, Candidate, Fit, Wanted, fit, folded};
use crate::sidebar::holds_rows;

/// Fewer names are searched sooner than a thread starts.
const WORTH_A_THREAD: usize = 50_000;
const MOST_THREADS: usize = 8;

/// The tables, collections, columns and functions of one connection.
///
/// All names are in one text, because looking through half a million separate ones takes longer
/// than a frame.
#[derive(Debug, Default)]
pub struct Names {
    objects: Vec<ObjectRef>,
    /// `public.orders`, then `public.orders.status` and so on, one after the other.
    text: String,
    folded: String,
    lines: Vec<Line>,
}

/// Places in the text.
#[derive(Debug, Clone, Copy)]
struct Line {
    start: usize,
    /// Where the part to show starts. It leaves out the schema, unless two tables share a name.
    shown: usize,
    name: usize,
    object: usize,
    of: NameOf,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum NameOf {
    Object,
    Column,
    Function,
}

/// The smallest goes first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct FoundName {
    pub fit: Fit,
    pub of: NameOf,
    pub length: usize,
    pub line: usize,
}

impl Names {
    pub fn new(objects: Vec<SavedObject>) -> Self {
        let objects: Vec<_> = objects
            .into_iter()
            .filter(|it| holds_rows(it.object.kind) || it.object.kind == ObjectKind::Function)
            .collect();
        let mut uses = HashMap::<&str, usize>::new();
        for name in objects.iter().filter_map(|it| it.object.path.last()) {
            *uses.entry(name).or_default() += 1;
        }
        let mut names = Self::default();
        for (position, SavedObject { object, fields }) in objects.iter().enumerate() {
            let Some((name, above)) = object.path.split_last() else {
                continue;
            };
            let schema = above.last().map(|schema| format!("{schema}."));
            let schema = schema.unwrap_or_default();
            let shown = match uses.get(name.as_str()) {
                Some(2..) => 0,
                Some(_) | None => schema.len(),
            };
            let table = format!("{schema}{name}");
            let of = match object.kind {
                ObjectKind::Function => NameOf::Function,
                ObjectKind::Database
                | ObjectKind::Schema
                | ObjectKind::Table
                | ObjectKind::View
                | ObjectKind::MaterializedView
                | ObjectKind::Type
                | ObjectKind::Collection => NameOf::Object,
            };
            names.add((position, of), (&table, shown, schema.len()));
            for field in fields {
                let column = format!("{table}.{}", field.path.join("."));
                names.add(
                    (position, NameOf::Column),
                    (&column, shown, table.len() + 1),
                );
            }
        }
        names.folded = folded(&names.text);
        names.objects = objects.into_iter().map(|it| it.object).collect();
        // They stay for as long as the app runs, and up to half of what they hold is spare.
        names.text.shrink_to_fit();
        names.folded.shrink_to_fit();
        names.lines.shrink_to_fit();
        names.objects.shrink_to_fit();
        names
    }

    fn add(&mut self, (object, of): (usize, NameOf), (line, shown, name): (&str, usize, usize)) {
        let start = self.text.len();
        self.lines.push(Line {
            start,
            shown: start + shown,
            name: start + name,
            object,
            of,
        });
        self.text.push_str(line);
        // No word that was typed has one, so none is found across two lines.
        self.text.push('\n');
    }

    /// Every name that has the words.
    pub fn find(&self, wanted: &[Wanted<'_>]) -> Vec<FoundName> {
        let in_each = self.lines.len().div_ceil(MOST_THREADS).max(WORTH_A_THREAD);
        let parts = (0..self.lines.len())
            .step_by(in_each)
            .map(|first| first..self.lines.len().min(first + in_each));
        thread::scope(|scope| {
            let searches: Vec<_> = parts
                .map(|part| scope.spawn(|| self.find_in(part, wanted)))
                .collect();
            searches
                .into_iter()
                .flat_map(|search| search.join().unwrap_or_else(|panic| resume_unwind(panic)))
                .collect()
        })
    }

    fn find_in(&self, lines: Range<usize>, wanted: &[Wanted<'_>]) -> Vec<FoundName> {
        let only_here = wanted.iter().filter(|it| it.also_in == AlsoIn::Nowhere);
        // The rarest is likely the longest, and a line without it needs no second look.
        if let Some(rarest) = only_here.max_by_key(|it| it.word.len()) {
            return self.find_with((rarest.word, lines), wanted);
        }
        let mut found: Vec<_> = wanted
            .iter()
            .flat_map(|any| self.find_with((any.word, lines.clone()), wanted))
            .collect();
        found.sort_by_key(|it| it.line);
        found.dedup_by_key(|it| it.line);
        found
    }

    /// The lines that have this one of the words, if they answer the others as well.
    fn find_with(
        &self,
        (word, lines): (&str, Range<usize>),
        wanted: &[Wanted<'_>],
    ) -> Vec<FoundName> {
        let start = self.lines[lines.start].start;
        let mut found = Vec::new();
        let mut line = lines.start;
        let mut looked_at = start;
        for (place, _) in self.folded[start..self.end(lines.end - 1)].match_indices(word) {
            let place = start + place;
            if place < looked_at {
                continue;
            }
            line += self.lines[line..lines.end].partition_point(|it| it.start <= place) - 1;
            looked_at = self.end(line) + 1;
            found.extend(self.look_at(line, wanted));
        }
        found
    }

    fn look_at(&self, line: usize, wanted: &[Wanted<'_>]) -> Option<FoundName> {
        let Line {
            start, name, of, ..
        } = self.lines[line];
        let end = self.end(line);
        let candidate = Candidate {
            folded: &self.folded[start..end],
            name: name - start,
        };
        let fit = fit(wanted, candidate)?;
        Some(FoundName {
            fit: match of {
                NameOf::Object | NameOf::Function => fit,
                NameOf::Column => fit.one_step_lower(),
            },
            of,
            length: end - name,
            line,
        })
    }

    fn end(&self, line: usize) -> usize {
        self.lines
            .get(line + 1)
            .map_or(self.text.len(), |next| next.start)
            - 1
    }

    pub fn what(&self, line: usize) -> NameOf {
        self.lines[line].of
    }

    pub fn shown(&self, line: usize) -> &str {
        &self.text[self.lines[line].shown..self.end(line)]
    }

    /// Without the table it is in. `None` for everything else.
    pub fn column(&self, line: usize) -> Option<&str> {
        let Line { name, of, .. } = self.lines[line];
        match of {
            NameOf::Column => Some(&self.text[name..self.end(line)]),
            NameOf::Object | NameOf::Function => None,
        }
    }

    /// For a column the table or collection it is in.
    pub fn object(&self, line: usize) -> &ObjectRef {
        &self.objects[self.lines[line].object]
    }
}
