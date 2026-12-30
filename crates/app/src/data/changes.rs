use std::{
    cmp::Ordering,
    collections::{BTreeMap, BTreeSet},
};

use datawicket_core::value::Value;

use crate::grid::Row;

/// A row of the view. A document is a row with one value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum RowId {
    /// Counted among the new ones, which stand above all others.
    New(usize),
    /// Counted among those that the server gave.
    Loaded(usize),
}

/// Everything that is not saved yet, and how to get back from it.
#[derive(Debug, Default)]
pub struct Changes {
    now: Edited,
    before: Vec<Edited>,
}

#[derive(Debug, Clone, Default)]
pub struct Edited {
    pub new: Vec<Row>,
    pub touched: BTreeMap<usize, Touched>,
    /// Those the server has already, from a save that did not get to the end.
    pub saved: BTreeSet<RowId>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Touched {
    /// As the server gave it.
    pub before: Row,
    /// `None` when it is to be deleted.
    pub after: Option<Row>,
}

impl Touched {
    /// A deleted row still shows what is in it.
    pub fn shown(&self) -> &Row {
        self.after.as_ref().unwrap_or(&self.before)
    }
}

impl Edited {
    pub fn id_at(&self, position: usize) -> RowId {
        match position.checked_sub(self.new.len()) {
            Some(loaded) => RowId::Loaded(loaded),
            None => RowId::New(position),
        }
    }

    pub fn position_of(&self, id: RowId) -> usize {
        match id {
            RowId::New(position) => position,
            RowId::Loaded(position) => self.new.len() + position,
        }
    }

    /// Every row that differs from what the server has.
    pub fn unsaved(&self) -> impl Iterator<Item = RowId> {
        let new = (0..self.new.len()).map(RowId::New);
        let touched = self.touched.keys().copied().map(RowId::Loaded);
        new.chain(touched).filter(|id| !self.saved.contains(id))
    }

    pub fn is_deleted(&self, id: RowId) -> bool {
        match id {
            RowId::New(_) => false,
            RowId::Loaded(position) => {
                let touched = self.touched.get(&position);
                touched.is_some_and(|it| it.after.is_none())
            }
        }
    }
}

impl Changes {
    pub fn now(&self) -> &Edited {
        &self.now
    }

    pub fn count(&self) -> usize {
        self.now.unsaved().count()
    }

    pub fn is_empty(&self) -> bool {
        self.count() == 0
    }

    pub fn can_undo(&self) -> bool {
        !self.before.is_empty()
    }

    fn change(&mut self, change: impl FnOnce(&mut Edited)) {
        let before = self.now.clone();
        change(&mut self.now);
        self.before.push(before);
    }

    pub fn undo(&mut self) {
        if let Some(before) = self.before.pop() {
            self.now = before;
        }
    }

    /// Everything but what the server has already.
    pub fn discard(&mut self) {
        let unsaved: Vec<_> = self.now.unsaved().collect();
        for id in unsaved.into_iter().rev() {
            self.give_up(id);
        }
    }

    /// Above the other new ones.
    pub fn add(&mut self, row: Row) {
        self.change(|now| {
            now.new.insert(0, row);
            now.renumber(|position| Some(position + 1));
        });
    }

    /// In one step. Each row comes with what it is now, and what it becomes.
    pub fn set(&mut self, rows: Vec<(RowId, Row, Row)>) {
        let differs = |(_, shown, after): &(RowId, Row, Row)| !is_same_row(shown, after);
        let rows: Vec<_> = rows.into_iter().filter(differs).collect();
        if rows.is_empty() {
            return;
        }
        self.change(|now| {
            for row in rows {
                now.set(row);
            }
        });
    }

    /// New rows are gone at once.
    pub fn delete(&mut self, rows: &[(RowId, Row)]) {
        self.change(|now| {
            let is_dropped = |position| rows.iter().any(|(id, _)| *id == RowId::New(position));
            let kept = now.new.iter().enumerate();
            let kept = kept.filter(|(position, _)| !is_dropped(*position));
            now.new = kept.map(|(_, row)| row.clone()).collect();
            now.renumber(|position| {
                let above = (0..position).filter(|it| is_dropped(*it)).count();
                (!is_dropped(position)).then_some(position - above)
            });
            let loaded = rows.iter().filter_map(|(id, shown)| match id {
                RowId::Loaded(position) => Some((*position, shown)),
                RowId::New(_) => None,
            });
            for (position, shown) in loaded {
                now.touch(position, (now.before(position, shown), None));
            }
        });
    }

    /// Somebody else changed the row, so the change starts from what the server has now.
    pub fn start_from(&mut self, position: usize, (before, after): (Row, Option<Row>)) {
        self.now.touch(position, (before, after));
        self.forget_past();
    }

    /// Gives up the change of one row.
    pub fn give_up(&mut self, id: RowId) {
        match id {
            RowId::New(gone) => {
                self.now.new.remove(gone);
                self.now.renumber(|position| match position.cmp(&gone) {
                    Ordering::Less => Some(position),
                    Ordering::Equal => None,
                    Ordering::Greater => Some(position - 1),
                });
            }
            RowId::Loaded(position) => {
                self.now.touched.remove(&position);
            }
        }
        self.forget_past();
    }

    /// What is on the server cannot be undone here any more.
    pub fn mark_saved(&mut self, saved: impl IntoIterator<Item = RowId>) {
        self.now.saved.extend(saved);
        self.forget_past();
    }

    fn forget_past(&mut self) {
        self.before.clear();
    }
}

impl Edited {
    fn before(&self, position: usize, shown: &Row) -> Row {
        let touched = self.touched.get(&position);
        touched.map_or_else(|| shown.clone(), |it| it.before.clone())
    }

    fn set(&mut self, (id, shown, after): (RowId, Row, Row)) {
        match id {
            RowId::New(position) => {
                if let Some(row) = self.new.get_mut(position) {
                    *row = after;
                }
            }
            RowId::Loaded(position) => {
                let before = self.before(position, &shown);
                self.touch(position, (before, Some(after)));
            }
        }
    }

    /// Keeps track of which are saved when the new ones move.
    fn renumber(&mut self, place: impl Fn(usize) -> Option<usize>) {
        let saved = self.saved.iter().filter_map(|id| match id {
            RowId::New(position) => place(*position).map(RowId::New),
            RowId::Loaded(_) => Some(*id),
        });
        self.saved = saved.collect();
    }

    fn touch(&mut self, position: usize, (before, after): (Row, Option<Row>)) {
        let is_back = after.as_ref().is_some_and(|it| is_same_row(it, &before));
        match is_back {
            true => self.touched.remove(&position),
            false => self.touched.insert(position, Touched { before, after }),
        };
    }
}

pub fn is_same_row(one: &Row, other: &Row) -> bool {
    one.len() == other.len() && one.iter().zip(other.iter()).all(|(a, b)| is_same(a, b))
}

/// `==` says that NaN differs from itself, and that `0.0` and `-0.0` are the same.
pub fn is_same(one: &Value, other: &Value) -> bool {
    match (one, other) {
        (Value::Double(one), Value::Double(other)) => one.to_bits() == other.to_bits(),
        // `==` compares the moments, but the server keeps the offset too.
        (Value::TimestampTz(one), Value::TimestampTz(other)) => {
            one == other && one.offset() == other.offset()
        }
        (Value::Array(one), Value::Array(other)) => {
            one.len() == other.len() && one.iter().zip(other).all(|(a, b)| is_same(a, b))
        }
        (Value::Document(one), Value::Document(other)) => {
            let fields = one.iter().zip(other);
            one.len() == other.len()
                && fields
                    .into_iter()
                    .all(|(a, b)| a.0 == b.0 && is_same(&a.1, &b.1))
        }
        (one, other) => one == other,
    }
}

#[cfg(test)]
mod tests {
    use time::macros::datetime;

    use super::*;

    fn row(values: &[i32]) -> Row {
        values.iter().copied().map(Value::Int32).collect()
    }

    fn unsaved(changes: &Changes) -> Vec<RowId> {
        changes.now().unsaved().collect()
    }

    #[test]
    fn values_are_the_same_only_when_nothing_differs() {
        let list = |value| Value::Array(vec![value]);
        let document = |name: &str| Value::Document(vec![(name.to_owned(), Value::Null)]);
        let nan = Value::Double(f64::NAN);
        for (one, other, expected) in [
            (nan.clone(), nan.clone(), true),
            (list(nan.clone()), list(nan), true),
            (Value::Double(0.0), Value::Double(-0.0), false),
            (list(Value::Double(0.0)), list(Value::Double(-0.0)), false),
            (Value::Int32(1), Value::Int64(1), false),
            (
                Value::TimestampTz(datetime!(2026-01-02 10:00 +10)),
                Value::TimestampTz(datetime!(2026-01-02 00:00 UTC)),
                false,
            ),
            (document("a"), document("a"), true),
            (document("a"), document("b"), false),
            (list(Value::Null), Value::Array(vec![]), false),
        ] {
            assert_eq!(is_same(&one, &other), expected, "{one:?} {other:?}");
        }
    }

    #[test]
    fn a_row_that_is_changed_back_is_not_changed() {
        let mut changes = Changes::default();
        let id = RowId::Loaded(3);
        changes.set(vec![(id, row(&[1, 2]), row(&[1, 5]))]);
        assert_eq!(unsaved(&changes), [id]);
        changes.set(vec![(id, row(&[1, 5]), row(&[1, 2]))]);
        assert!(changes.is_empty());
        changes.undo();
        assert_eq!(changes.now().touched[&3].shown(), &row(&[1, 5]));
        assert_eq!(changes.now().touched[&3].before, row(&[1, 2]));
    }

    #[test]
    fn setting_what_is_there_is_no_step_to_undo() {
        let mut changes = Changes::default();
        changes.set(vec![(RowId::Loaded(0), row(&[1]), row(&[1]))]);
        assert!(!changes.can_undo());
    }

    #[test]
    fn undo_goes_back_one_step_at_a_time() {
        let mut changes = Changes::default();
        changes.add(row(&[7]));
        changes.set(vec![(RowId::New(0), row(&[7]), row(&[8]))]);
        changes.delete(&[(RowId::New(0), row(&[8])), (RowId::Loaded(2), row(&[2]))]);
        assert_eq!(unsaved(&changes), [RowId::Loaded(2)]);
        assert!(changes.now().is_deleted(RowId::Loaded(2)));
        changes.undo();
        assert_eq!(changes.now().new, [row(&[8])]);
        assert_eq!(unsaved(&changes), [RowId::New(0)]);
        changes.undo();
        changes.undo();
        assert!(changes.is_empty() && !changes.can_undo());
    }

    #[test]
    fn a_deleted_row_keeps_what_the_server_gave() {
        let mut changes = Changes::default();
        changes.set(vec![(RowId::Loaded(0), row(&[1]), row(&[2]))]);
        changes.delete(&[(RowId::Loaded(0), row(&[2]))]);
        assert_eq!(changes.now().touched[&0].before, row(&[1]));
        assert_eq!(changes.now().touched[&0].shown(), &row(&[1]));
    }

    #[test]
    fn what_is_saved_neither_counts_nor_comes_back() {
        let mut changes = Changes::default();
        let positions = [0, 1].map(RowId::Loaded);
        changes.set(positions.map(|id| (id, row(&[1]), row(&[2]))).to_vec());
        changes.mark_saved([RowId::Loaded(0)]);
        assert_eq!(unsaved(&changes), [RowId::Loaded(1)]);
        assert!(!changes.can_undo());
    }

    #[test]
    fn a_new_row_that_is_saved_stays_so_when_others_come_and_go() {
        let mut changes = Changes::default();
        changes.add(row(&[1]));
        changes.mark_saved([RowId::New(0)]);
        changes.add(row(&[2]));
        changes.add(row(&[3]));
        assert_eq!(unsaved(&changes), [RowId::New(0), RowId::New(1)]);
        changes.delete(&[(RowId::New(0), row(&[3]))]);
        assert_eq!(unsaved(&changes), [RowId::New(0)]);
        changes.give_up(RowId::New(0));
        assert!(changes.is_empty());
        assert_eq!(changes.now().new, [row(&[1])]);
    }

    #[test]
    fn new_rows_stand_above_the_others() {
        let mut changes = Changes::default();
        changes.add(row(&[1]));
        changes.add(row(&[2]));
        let now = changes.now();
        assert_eq!(now.new, [row(&[2]), row(&[1])]);
        for (position, id) in [
            (0, RowId::New(0)),
            (1, RowId::New(1)),
            (2, RowId::Loaded(0)),
            (9, RowId::Loaded(7)),
        ] {
            assert_eq!(now.id_at(position), id);
            assert_eq!(now.position_of(id), position);
        }
    }
}
