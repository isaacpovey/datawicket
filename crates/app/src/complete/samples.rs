use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

use datawicket_core::catalog::ObjectRef;
use gpui::Task;

/// The session does not take another one any sooner either.
const KEPT_FOR: Duration = Duration::from_secs(10 * 60);
/// A script can name as many collections as it likes. The rest go without until some are old:
/// if they took turns, they would ask the server over and over.
const MOST_KEPT: usize = 100;

/// The samples of collections that somebody wrote about, each asked for once.
#[derive(Default)]
pub struct Samples {
    asked: HashMap<ObjectRef, Asked>,
}

struct Asked {
    at: Instant,
    _work: Task<()>,
}

impl Samples {
    /// Forgets the ones that are too old, and gives back which.
    pub fn expire(&mut self, now: Instant) -> Vec<ObjectRef> {
        let is_old = |_: &ObjectRef, asked: &mut Asked| now - asked.at >= KEPT_FOR;
        self.asked.extract_if(is_old).map(|(old, _)| old).collect()
    }

    /// Whether to ask for one. Not again after it failed, until that is too old as well.
    pub fn lacks(&self, object: &ObjectRef) -> bool {
        self.asked.len() < MOST_KEPT && !self.asked.contains_key(object)
    }

    pub fn ask(&mut self, object: ObjectRef, (at, work): (Instant, Task<()>)) {
        self.asked.insert(object, Asked { at, _work: work });
    }

    /// It can be asked for again.
    pub fn forget(&mut self, object: &ObjectRef) {
        self.asked.remove(object);
    }

    /// Also ends the ones that are on their way.
    pub fn clear(&mut self) {
        self.asked.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::complete::sql::tests::shop;

    #[test]
    fn each_is_asked_for_once_until_it_is_old() {
        let object = |number: usize| shop::table(&format!("activity.orders_{number}"));
        let mut samples = Samples::default();
        let start = Instant::now();
        let mut at = start;
        for number in 0..MOST_KEPT {
            assert!(samples.lacks(&object(number)));
            samples.ask(object(number), (at, Task::ready(())));
            assert!(!samples.lacks(&object(number)));
            at += Duration::from_secs(1);
        }
        assert!(!samples.lacks(&object(MOST_KEPT)));

        let old = samples.expire(start + KEPT_FOR);
        assert_eq!(old, [object(0)]);
        assert!(samples.lacks(&object(MOST_KEPT)));
        assert!(!samples.lacks(&object(1)));
        samples.forget(&object(1));
        assert!(samples.lacks(&object(1)));
    }
}
