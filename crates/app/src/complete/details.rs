use std::collections::VecDeque;

use datawicket_core::catalog::ObjectRef;
use gpui::Task;

use super::sql::TableDetail;

/// More than anybody looks at in a while.
const MOST_KEPT: usize = 50;

pub enum Detail {
    Loading { _work: Task<()> },
    Known(TableDetail),
    Failed,
}

/// What the server said about the tables that were asked for last.
#[derive(Default)]
pub struct Details {
    /// The next one to go is in front.
    kept: VecDeque<(ObjectRef, Detail)>,
}

impl Details {
    pub fn get(&self, object: &ObjectRef) -> Option<&Detail> {
        self.kept
            .get(self.position(object)?)
            .map(|(_, detail)| detail)
    }

    /// Whether it is here. If so, the others go first.
    pub fn renew(&mut self, object: &ObjectRef) -> bool {
        let Some(entry) = self.remove(object) else {
            return false;
        };
        self.kept.push_back(entry);
        true
    }

    pub fn insert(&mut self, object: ObjectRef, detail: Detail) {
        self.remove(&object);
        self.kept.push_back((object, detail));
        if self.kept.len() > MOST_KEPT {
            self.kept.pop_front();
        }
    }

    /// Ends the loading of one, if it is still wanted. Without a detail it can be asked for again.
    pub fn finish(&mut self, object: &ObjectRef, detail: Option<Detail>) {
        let Some(position) = self.position(object) else {
            return;
        };
        match detail {
            Some(detail) => self.kept[position].1 = detail,
            None => {
                self.kept.remove(position);
            }
        }
    }

    fn position(&self, object: &ObjectRef) -> Option<usize> {
        self.kept.iter().position(|(kept, _)| kept == object)
    }

    fn remove(&mut self, object: &ObjectRef) -> Option<(ObjectRef, Detail)> {
        self.kept.remove(self.position(object)?)
    }

    pub fn clear(&mut self) {
        self.kept.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::complete::sql::tests::shop;

    #[test]
    fn the_tables_that_were_asked_for_last_are_kept() {
        let table = |number: usize| shop::table(&format!("public.orders_{number}"));
        let mut details = Details::default();
        for number in 0..MOST_KEPT {
            details.insert(table(number), Detail::Failed);
        }
        assert!(details.renew(&table(0)));
        details.insert(table(MOST_KEPT), Detail::Failed);
        details.insert(table(MOST_KEPT), Detail::Failed);

        let is_kept = |number: &usize| details.get(&table(*number)).is_some();
        let gone: Vec<_> = (0..=MOST_KEPT).filter(|it| !is_kept(it)).collect();
        assert_eq!(gone, [1]);
        assert!(!details.renew(&table(1)));
    }

    #[test]
    fn an_answer_does_not_count_as_asking() {
        let table = |number: usize| shop::table(&format!("public.orders_{number}"));
        let mut details = Details::default();
        for number in 0..MOST_KEPT {
            details.insert(table(number), Detail::Failed);
        }
        details.finish(&table(0), Some(Detail::Failed));
        details.insert(table(MOST_KEPT), Detail::Failed);
        assert!(details.get(&table(0)).is_none());
        // It is too late for this one.
        details.finish(&table(0), Some(Detail::Failed));
        assert!(details.get(&table(0)).is_none());
        details.finish(&table(1), None);
        assert!(details.get(&table(1)).is_none());
    }
}
