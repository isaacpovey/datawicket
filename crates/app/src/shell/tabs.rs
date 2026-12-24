/// Open tabs in order, and which one is in front.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tabs<T> {
    open: Vec<T>,
    active: usize,
}

impl<T> Tabs<T> {
    pub fn restore(open: Vec<T>, active: usize) -> Self {
        let last = open.len().saturating_sub(1);
        Self {
            open,
            active: active.min(last),
        }
    }

    pub fn open(&mut self, tab: T) {
        self.open.push(tab);
        self.active = self.open.len() - 1;
    }

    /// Does nothing when there is no tab at this position.
    pub fn activate(&mut self, position: usize) {
        if position < self.open.len() {
            self.active = position;
        }
    }

    /// The tab after the closed one comes to the front, or the one before if it was the last.
    pub fn close_active(&mut self) {
        self.close(self.active);
    }

    /// The tab in front stays there, unless it is the one that is closed.
    pub fn close(&mut self, position: usize) {
        if position >= self.open.len() {
            return;
        }
        self.open.remove(position);
        if position < self.active {
            self.active -= 1;
        }
        self.active = self.active.min(self.open.len().saturating_sub(1));
    }

    pub fn active(&self) -> Option<&T> {
        self.open.get(self.active)
    }

    pub fn active_position(&self) -> usize {
        self.active
    }

    pub fn iter(&self) -> impl Iterator<Item = &T> {
        self.open.iter()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tabs(names: &[&'static str], active: usize) -> Tabs<&'static str> {
        Tabs::restore(names.to_vec(), active)
    }

    #[test]
    fn a_new_tab_goes_last_and_comes_to_the_front() {
        let mut open = tabs(&["orders", "events"], 0);
        open.open("query");
        assert_eq!(open, tabs(&["orders", "events", "query"], 2));
    }

    #[test]
    fn closing_brings_the_next_tab_forward() {
        let cases = [
            (0, tabs(&["b", "c"], 0)),
            (1, tabs(&["a", "c"], 1)),
            (2, tabs(&["a", "b"], 1)),
        ];
        for (active, expected) in cases {
            let mut open = tabs(&["a", "b", "c"], active);
            open.close_active();
            assert_eq!(open, expected);
        }
    }

    #[test]
    fn closing_another_tab_leaves_the_same_one_in_front() {
        for (closed, expected) in [
            (0, tabs(&["b", "c"], 0)),
            (2, tabs(&["a", "b"], 1)),
            (3, tabs(&["a", "b", "c"], 1)),
        ] {
            let mut open = tabs(&["a", "b", "c"], 1);
            open.close(closed);
            assert_eq!(open, expected);
        }
    }

    #[test]
    fn closing_the_only_tab_leaves_none() {
        let mut open = tabs(&["a"], 0);
        open.close_active();
        assert_eq!(open.active(), None);
        open.close_active();
        assert_eq!(open, tabs(&[], 0));
    }

    #[test]
    fn going_to_a_tab_that_is_not_there_changes_nothing() {
        let mut open = tabs(&["a", "b"], 1);
        open.activate(8);
        assert_eq!(open.active(), Some(&"b"));
        open.activate(0);
        assert_eq!(open.active(), Some(&"a"));
    }

    #[test]
    fn a_saved_position_past_the_end_becomes_the_last_tab() {
        assert_eq!(tabs(&["a", "b"], 7).active(), Some(&"b"));
        assert_eq!(tabs(&[], 7).active(), None);
    }
}
