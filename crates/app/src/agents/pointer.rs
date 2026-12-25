use crate::search_list::Step;

/// What the keyboard points at in a list that can change under it. Points at nothing once that
/// item is gone, so that a key never acts on whatever took its place.
pub struct Pointer<Id> {
    rows: Vec<Id>,
    position: usize,
    is_lost: bool,
}

impl<Id: PartialEq> Pointer<Id> {
    pub fn new(rows: Vec<Id>) -> Self {
        Self {
            rows,
            position: 0,
            is_lost: false,
        }
    }

    pub fn rows(&self) -> &[Id] {
        &self.rows
    }

    pub fn list(&mut self, rows: Vec<Id>) {
        let same = self
            .selected()
            .and_then(|selected| rows.iter().position(|row| row == selected));
        self.is_lost = same.is_none();
        self.position = same.unwrap_or(self.position);
        self.rows = rows;
    }

    /// The first step after the item was lost only shows where the keyboard is.
    pub fn step(&mut self, step: Step) {
        let position = match (self.is_lost, step) {
            (true, Step::Previous | Step::Next) => self.position,
            (false, Step::Previous) => self.position.saturating_sub(1),
            (false, Step::Next) => self.position + 1,
        };
        self.position = position.min(self.rows.len().saturating_sub(1));
        self.is_lost = false;
    }

    /// Stays where it is, and returns `false`, when the item is gone.
    #[must_use]
    pub fn point_at(&mut self, item: &Id) -> bool {
        let position = self.rows.iter().position(|row| row == item);
        if let Some(position) = position {
            self.position = position;
            self.is_lost = false;
        }
        position.is_some()
    }

    pub fn selected(&self) -> Option<&Id> {
        match self.is_lost {
            true => None,
            false => self.rows.get(self.position),
        }
    }

    pub fn position(&self) -> usize {
        self.position
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stays_on_its_item_wherever_that_goes() {
        let mut pointer = Pointer::new(vec!["a", "b", "c"]);
        pointer.step(Step::Next);
        pointer.list(vec!["b", "c", "a"]);
        assert_eq!(pointer.selected(), Some(&"b"));
    }

    #[test]
    fn points_at_nothing_once_its_item_is_gone() {
        let mut pointer = Pointer::new(vec!["a", "b", "c"]);
        pointer.step(Step::Next);
        pointer.list(vec!["a", "c"]);
        assert_eq!(pointer.selected(), None);
        pointer.step(Step::Next);
        assert_eq!(pointer.selected(), Some(&"c"));
    }

    #[test]
    fn stops_at_both_ends() {
        let mut pointer = Pointer::new(vec!["a", "b"]);
        pointer.step(Step::Previous);
        assert_eq!(pointer.selected(), Some(&"a"));
        pointer.step(Step::Next);
        pointer.step(Step::Next);
        assert_eq!(pointer.selected(), Some(&"b"));
        assert_eq!(Pointer::<&str>::new(vec![]).selected(), None);
    }
}
