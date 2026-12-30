//! What to do about a row that somebody else changed after it was read.

use std::collections::BTreeSet;

use datawicket_core::value::Value;
use gpui::SharedString;

use super::{
    changes::{Touched, is_same},
    edits::Rows,
};
use crate::grid::{Row, cell_text, full_text, one_line};

#[derive(Debug, Clone, PartialEq)]
pub struct Conflict {
    /// Among the rows that the server gave.
    pub position: usize,
    pub found: Found,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Found {
    /// The row is not there any more.
    Gone,
    /// It is there, and different.
    Changed { now: Row, clashes: Vec<Clash> },
    /// The same, for a row that is to be deleted. The clashes are only there to be read.
    ToDelete { now: Row, clashes: Vec<Clash> },
}

/// A place that both changed. It has no value where one of them took it away.
#[derive(Debug, Clone, PartialEq)]
pub struct Clash {
    /// The names on the way there. Empty for a document that has to be taken as a whole.
    pub path: Vec<String>,
    pub now: Option<Value>,
    pub mine: Option<Value>,
    pub pick: Pick,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pick {
    Now,
    Mine,
}

/// Before the first difference, so that it can be found again.
const SHARED: usize = 12;

impl Clash {
    pub fn name(&self) -> SharedString {
        match self.path[..] {
            [] => "document".into(),
            _ => one_line(&self.path.join(".")),
        }
    }

    /// What is there now and what is mine, as texts that are never the same.
    pub fn told_apart(&self) -> (SharedString, SharedString) {
        let shown = |value: &Option<Value>| {
            let value = value.as_ref();
            value.map_or_else(|| "no value".into(), cell_text)
        };
        let short = (shown(&self.now), shown(&self.mine));
        let (true, Some(now), Some(mine)) = (short.0 == short.1, &self.now, &self.mine) else {
            return short;
        };
        let (now_text, mine_text) = (full_text(now), full_text(mine));
        let same = now_text.chars().zip(mine_text.chars());
        let same = same.take_while(|(one, other)| one == other).count();
        if now_text == mine_text {
            let typed = |value| format!("{} ({})", short.0, type_name(value)).into();
            return (typed(now), typed(mine));
        }
        let from = |text: String| {
            let rest: String = text.chars().skip(same.saturating_sub(SHARED)).collect();
            one_line(&format!("…{rest}"))
        };
        (from(now_text), from(mine_text))
    }
}

fn type_name(value: &Value) -> &str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "true or false",
        Value::Int32(_) => "int",
        Value::Int64(_) => "long",
        Value::Double(_) => "double",
        Value::Decimal(_) => "decimal",
        Value::Text(_) => "text",
        Value::Bytes(_) => "bytes",
        Value::Uuid(_) => "UUID",
        Value::Date(_) => "date",
        Value::Time(_) => "time",
        Value::Timestamp(_) => "timestamp",
        Value::TimestampTz(_) => "timestamp with time zone",
        Value::Json(_) => "JSON",
        Value::ObjectId(_) => "ObjectId",
        Value::Array(_) => "list",
        Value::Document(_) => "document",
        Value::Tagged { type_name, .. } => type_name,
    }
}

type Named = [(String, Value)];

fn find<'a>(fields: &'a Named, name: &str) -> Option<&'a Value> {
    let field = fields.iter().find(|(it, _)| it == name);
    field.map(|(_, value)| value)
}

pub fn is_same_field(one: Option<&Value>, other: Option<&Value>) -> bool {
    match (one, other) {
        (Some(one), Some(other)) => is_same(one, other),
        (None, None) => true,
        (Some(_), None) | (None, Some(_)) => false,
    }
}

/// The names in either one, each once.
fn names<'a>(one: &'a Named, other: &'a Named) -> impl Iterator<Item = &'a str> {
    let others = other.iter().filter(|(name, _)| find(one, name).is_none());
    one.iter().chain(others).map(|(name, _)| name.as_str())
}

/// The fields as they are now, with each that only I have right behind the one it followed. `None`
/// when that cannot be, or when a name is there twice.
fn order<'a>((before, now, mine): (&Named, &'a Named, &'a Named)) -> Option<Vec<&'a str>> {
    let is_in = |fields: &Named, name: &str| find(fields, name).is_some();
    let is_known = |name: &str| is_in(before, name) && is_in(now, name);
    let has_place = mine.iter().all(|(name, _)| is_known(name)) || can_go_by_name(mine, now);
    if !has_place || !can_go_by_name(before, mine) || !can_go_by_name(now, now) {
        return None;
    }
    let mut order: Vec<_> = now.iter().map(|(name, _)| name.as_str()).collect();
    for (position, (name, value)) in mine.iter().enumerate() {
        let is_untouched = is_same_field(find(before, name), Some(value));
        if is_in(now, name) || is_untouched {
            continue;
        }
        let place = match position.checked_sub(1) {
            Some(above) => 1 + order.iter().position(|it| *it == mine[above].0)?,
            None => 0,
        };
        order.insert(place, name);
    }
    Some(order)
}

/// Whether each name is there once, and those in both are in the same order.
fn can_go_by_name(before: &Named, after: &Named) -> bool {
    let is_once = |fields: &Named| {
        let names: BTreeSet<_> = fields.iter().map(|(name, _)| name).collect();
        names.len() == fields.len()
    };
    let kept = before
        .iter()
        .filter(|(name, _)| find(after, name).is_some());
    let same = after
        .iter()
        .filter(|(name, _)| find(before, name).is_some());
    is_once(before) && is_once(after) && kept.map(|it| &it.0).eq(same.map(|it| &it.0))
}

/// One value as it was read, as the server has it now, and as I made it.
#[derive(Clone, Copy)]
struct Versions<'a> {
    before: Option<&'a Value>,
    now: Option<&'a Value>,
    mine: Option<&'a Value>,
}

/// Puts together what both of them changed.
struct Merge<'a> {
    /// A column is saved as a whole, and a document by its fields.
    saved: Saved,
    /// Asked about each place that both changed.
    choose: &'a mut dyn FnMut(&[String], Versions<'_>) -> Pick,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Saved {
    ByColumn,
    ByField,
}

impl Merge<'_> {
    fn value(&mut self, versions: Versions<'_>, path: &[String]) -> Option<Value> {
        let Versions { before, now, mine } = versions;
        if is_same_field(before, mine) || is_same_field(now, mine) {
            return now.cloned();
        }
        if is_same_field(before, now) {
            return mine.cloned();
        }
        if let Some(merged) = self.inside(versions, path) {
            return Some(merged);
        }
        match (self.choose)(path, versions) {
            Pick::Now => now.cloned(),
            Pick::Mine => mine.cloned(),
        }
    }

    /// `None` when it can only be taken as a whole.
    fn inside(&mut self, versions: Versions<'_>, path: &[String]) -> Option<Value> {
        if self.saved == Saved::ByColumn && !path.is_empty() {
            return None;
        }
        match (versions.before?, versions.now?, versions.mine?) {
            (Value::Document(before), Value::Document(now), Value::Document(mine)) => {
                let order = order((before, now, mine))?;
                let fields = order.into_iter().filter_map(|name| {
                    let versions = Versions {
                        before: find(before, name),
                        now: find(now, name),
                        mine: find(mine, name),
                    };
                    let value = self.value(versions, &below(path, name))?;
                    Some((name.to_owned(), value))
                });
                Some(Value::Document(fields.collect()))
            }
            (Value::Array(before), Value::Array(now), Value::Array(mine))
                if before.len() == now.len() && before.len() == mine.len() =>
            {
                let items = before.iter().zip(now).zip(mine).enumerate();
                let items = items.filter_map(|(position, ((before, now), mine))| {
                    let versions = Versions {
                        before: Some(before),
                        now: Some(now),
                        mine: Some(mine),
                    };
                    self.value(versions, &below(path, &position.to_string()))
                });
                Some(Value::Array(items.collect()))
            }
            _ => None,
        }
    }
}

fn below(path: &[String], name: &str) -> Vec<String> {
    path.iter().cloned().chain([name.to_owned()]).collect()
}

impl Found {
    pub fn new(rows: &Rows<'_>, (mine, now): (&Touched, Option<Row>)) -> Self {
        let Some(now) = now else {
            return Self::Gone;
        };
        let mut clashes = Vec::new();
        let mut note = |path: &[String], versions: Versions<'_>| {
            clashes.push(Clash {
                path: path.to_vec(),
                now: versions.now.cloned(),
                mine: versions.mine.cloned(),
                pick: Pick::Mine,
            });
            Pick::Mine
        };
        if mine.after.is_some() {
            merge(rows, (mine, &now), &mut note);
            return Self::Changed { now, clashes };
        }
        let (before, there) = (rows.given(&mine.before), rows.given(&now));
        for name in names(&before, &there) {
            let (mine, now) = (find(&before, name), find(&there, name));
            if !is_same_field(mine, now) {
                let before = mine;
                note(&[name.to_owned()], Versions { before, now, mine });
            }
        }
        Self::ToDelete { now, clashes }
    }

    pub fn clashes(&self) -> &[Clash] {
        match self {
            Self::Gone => &[],
            Self::Changed { clashes, .. } | Self::ToDelete { clashes, .. } => clashes,
        }
    }

    pub fn pick(&mut self, (position, pick): (usize, Pick)) {
        if let Self::Changed { clashes, .. } = self
            && let Some(clash) = clashes.get_mut(position)
        {
            clash.pick = pick;
        }
    }
}

/// What the row becomes: as it is now, with what only I changed, and what was picked.
pub fn merged(rows: &Rows<'_>, (mine, now, clashes): (&Touched, &Row, &[Clash])) -> Row {
    let mut picked = |path: &[String], _: Versions<'_>| {
        let clash = clashes.iter().find(|clash| clash.path == path);
        clash.map_or(Pick::Mine, |clash| clash.pick)
    };
    merge(rows, (mine, now), &mut picked)
}

fn merge(
    rows: &Rows<'_>,
    (mine, now): (&Touched, &Row),
    choose: &mut dyn FnMut(&[String], Versions<'_>) -> Pick,
) -> Row {
    let Some(after) = &mine.after else {
        return now.clone();
    };
    let document = |row: &Row| Value::Document(rows.given(row));
    let (before, there, after) = (document(&mine.before), document(now), document(after));
    let versions = Versions {
        before: Some(&before),
        now: Some(&there),
        mine: Some(&after),
    };
    let saved = match rows.columns {
        Some(_) => Saved::ByColumn,
        None => Saved::ByField,
    };
    let merged = Merge { saved, choose }.value(versions, &[]);
    match (saved, merged) {
        (Saved::ByColumn, Some(Value::Document(fields))) => {
            fields.into_iter().map(|(_, value)| value).collect()
        }
        (_, merged) => merged.into_iter().collect(),
    }
}

#[cfg(test)]
mod tests {
    use datawicket_core::catalog::{ObjectKind, ObjectRef};

    use super::*;

    fn cart(fields: &[(&str, i32)]) -> Row {
        let fields = fields.iter();
        let fields = fields.map(|(name, value)| ((*name).to_owned(), Value::Int32(*value)));
        [Value::Document(fields.collect())].into()
    }

    fn with_rows<T>(act: impl FnOnce(&Rows<'_>) -> T) -> T {
        let object = ObjectRef {
            kind: ObjectKind::Collection,
            path: vec!["activity".to_owned(), "carts".to_owned()],
        };
        act(&Rows {
            object: &object,
            key: &["_id".to_owned()],
            columns: None,
        })
    }

    fn mine() -> Touched {
        Touched {
            before: cart(&[("_id", 1), ("a", 1), ("b", 1), ("c", 1)]),
            after: Some(cart(&[("_id", 1), ("a", 2), ("b", 2), ("d", 2)])),
        }
    }

    #[test]
    fn only_fields_that_both_changed_need_a_choice() {
        with_rows(|rows| {
            let now = cart(&[("_id", 1), ("a", 3), ("b", 1), ("c", 1), ("e", 3)]);
            let mut found = Found::new(rows, (&mine(), Some(now.clone())));
            let names: Vec<_> = found
                .clashes()
                .iter()
                .map(|it| it.path[0].as_str())
                .collect();
            assert_eq!(names, ["a"]);
            assert_eq!(found.clashes()[0].now, Some(Value::Int32(3)));
            assert_eq!(found.clashes()[0].mine, Some(Value::Int32(2)));
            for (pick, a) in [(Pick::Mine, 2), (Pick::Now, 3)] {
                found.pick((0, pick));
                let merged = merged(rows, (&mine(), &now, found.clashes()));
                let expected = [("_id", 1), ("a", a), ("b", 2), ("d", 2), ("e", 3)];
                assert_eq!(merged, cart(&expected));
            }
        });
    }

    /// The fields of a document, all with the same value.
    fn fields(names: &[&str]) -> Row {
        cart(&names.iter().map(|name| (*name, 1)).collect::<Vec<_>>())
    }

    #[test]
    fn a_field_that_i_added_stays_behind_the_one_it_followed() {
        for (mine, now, expected) in [
            (
                &["x", "a", "b"][..],
                &["a", "b", "z"][..],
                &["x", "a", "b", "z"][..],
            ),
            (&["a", "x", "b"], &["a", "b", "z"], &["a", "x", "b", "z"]),
            (&["a", "b", "x"], &["z", "a", "b"], &["z", "a", "b", "x"]),
            (
                &["a", "x", "y", "b"],
                &["a", "b", "z"],
                &["a", "x", "y", "b", "z"],
            ),
            // Both added one at the same place.
            (&["x", "a", "b"], &["z", "a", "b"], &["x", "z", "a", "b"]),
            (&["a", "x", "b"], &["a", "z", "b"], &["a", "x", "z", "b"]),
            (&["a", "b", "x"], &["a", "b", "z"], &["a", "b", "x", "z"]),
        ] {
            let touched = Touched {
                before: fields(&["a", "b"]),
                after: Some(fields(mine)),
            };
            let now = fields(now);
            with_rows(|rows| {
                let found = Found::new(rows, (&touched, Some(now.clone())));
                assert_eq!(found.clashes(), []);
                assert_eq!(merged(rows, (&touched, &now, &[])), fields(expected));
            });
        }
    }

    #[test]
    fn a_document_whose_order_cannot_be_kept_is_taken_as_a_whole() {
        for (mine, now) in [
            // What it followed is gone.
            (&["a", "x", "b"][..], &["b"][..]),
            // It would have to be behind one and in front of the other.
            (&["a", "x", "b"], &["b", "a"]),
            // Both added the same one, at different places.
            (&["a", "x", "b"], &["a", "b", "x"]),
        ] {
            let touched = Touched {
                before: fields(&["a", "b"]),
                after: Some(fields(mine)),
            };
            let now = fields(now);
            let mut found = with_rows(|rows| Found::new(rows, (&touched, Some(now.clone()))));
            assert_eq!(found.clashes().len(), 1);
            assert!(found.clashes()[0].path.is_empty());
            let mut merged_with = |pick| {
                found.pick((0, pick));
                with_rows(|rows| merged(rows, (&touched, &now, found.clashes())))
            };
            assert_eq!(merged_with(Pick::Mine), fields(mine));
            assert_eq!(merged_with(Pick::Now), now);
        }
    }

    #[test]
    fn a_field_that_was_taken_away_there_clashes_too() {
        with_rows(|rows| {
            let now = cart(&[("_id", 1), ("b", 2), ("c", 1)]);
            let found = Found::new(rows, (&mine(), Some(now)));
            // Both made "b" the same.
            let [clash] = found.clashes() else {
                panic!("one field differs");
            };
            assert_eq!(
                (&clash.path[..], &clash.now),
                (&["a".to_owned()][..], &None)
            );
        });
    }

    #[test]
    fn values_that_look_the_same_are_told_apart() {
        let long = |end: &str| Value::Text("a".repeat(100_000) + end);
        for (now, mine) in [
            (long("b"), long("c")),
            (long(""), long("c")),
            (Value::Int32(1), Value::Double(1.)),
            (Value::Text("null".to_owned()), Value::Null),
        ] {
            let clash = Clash {
                path: vec!["note".to_owned()],
                now: Some(now),
                mine: Some(mine),
                pick: Pick::Mine,
            };
            let (now, mine) = clash.told_apart();
            assert_ne!(now, mine);
            assert!(now.chars().count() < 1_000);
        }
    }

    #[test]
    fn a_deletion_shows_what_changed_and_a_row_that_is_gone_shows_nothing() {
        with_rows(|rows| {
            let mine = Touched {
                after: None,
                ..mine()
            };
            let now = cart(&[("_id", 1), ("a", 9), ("b", 1), ("c", 1)]);
            let found = Found::new(rows, (&mine, Some(now)));
            assert!(matches!(&found, Found::ToDelete { clashes, .. } if clashes.len() == 1));
            assert_eq!(Found::new(rows, (&mine, None)), Found::Gone);
        });
    }
}
