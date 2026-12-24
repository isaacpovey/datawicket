use std::ops::Range;

/// More typed letters than this find nothing.
const LONGEST_TYPED: usize = 100;
/// Letters after these are not looked at.
const LONGEST_NAME: usize = 200;

/// How well a name answers what was typed, best first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Fit {
    Exact,
    Start,
    /// `pa` in `placed_at`: every letter starts a part, or follows the one before it.
    PartStarts,
    Scattered,
}

/// What was typed, ready to be compared with many names.
pub struct Typed {
    letters: Vec<char>,
}

impl Typed {
    pub fn new(typed: &str) -> Self {
        Self {
            letters: typed.chars().map(folded).collect(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.letters.is_empty()
    }

    pub fn fit(&self, name: &str) -> Option<Fit> {
        let typed = &*self.letters;
        let mut letters = name.chars().map(folded).take(LONGEST_NAME);
        if typed.iter().all(|letter| letters.next() == Some(*letter)) {
            return Some(match letters.next() {
                None => Fit::Exact,
                Some(_) => Fit::Start,
            });
        }
        let mut letters = name.chars().map(folded).take(LONGEST_NAME);
        let is_there = typed.iter().all(|letter| letters.any(|it| it == *letter));
        if !is_there || typed.len() > LONGEST_TYPED {
            return None;
        }
        Some(match self.part_starts(&characters(name)) {
            Some(_) => Fit::PartStarts,
            None => Fit::Scattered,
        })
    }

    /// The parts of a name to point out, in bytes.
    pub fn matched(&self, name: &str) -> Vec<Range<usize>> {
        let characters = characters(name);
        let found = match self.fit(name) {
            None => vec![],
            Some(Fit::Exact | Fit::Start) => (0..self.letters.len()).collect(),
            Some(Fit::PartStarts) => self.part_starts(&characters).unwrap_or_default(),
            Some(Fit::Scattered) => self.scattered(&characters),
        };
        let ranges = found.into_iter().map(|position| {
            let (start, character) = characters[position];
            start..start + character.len_utf8()
        });
        ranges.fold(Vec::new(), |mut joined: Vec<Range<usize>>, range| {
            match joined.last_mut() {
                Some(last) if last.end == range.start => last.end = range.end,
                _ => joined.push(range),
            }
            joined
        })
    }

    fn scattered(&self, name: &[(usize, char)]) -> Vec<usize> {
        let mut left = name.iter().enumerate();
        self.letters
            .iter()
            .filter_map(|letter| Some(left.find(|(_, (_, it))| folded(*it) == *letter)?.0))
            .collect()
    }

    /// Where each letter was found.
    fn part_starts(&self, name: &[(usize, char)]) -> Option<Vec<usize>> {
        // For each letter, the places where it can be found when all before it were found too
        let mut found: Vec<Vec<usize>> = Vec::with_capacity(self.letters.len());
        for letter in &self.letters {
            let before = found.last();
            let first = before.map_or(0, |before| before[0] + 1);
            let places: Vec<_> = (first..name.len())
                .filter(|place| folded(name[*place].1) == *letter)
                .filter(|place| {
                    let follows = before.is_some_and(|it| it.binary_search(&(place - 1)).is_ok());
                    follows || starts_part(name, *place)
                })
                .collect();
            if places.is_empty() {
                return None;
            }
            found.push(places);
        }
        let mut path = Vec::with_capacity(found.len());
        for places in found.iter().rev() {
            let place = match path.last() {
                None => places[0],
                Some(after) => step_back(name, places, *after)?,
            };
            path.push(place);
        }
        path.reverse();
        Some(path)
    }
}

/// The letter right before, or the first one when a new part starts after it.
fn step_back(name: &[(usize, char)], places: &[usize], after: usize) -> Option<usize> {
    match places.binary_search(&(after - 1)) {
        Ok(place) => Some(places[place]),
        Err(_) if starts_part(name, after) => places.first().copied(),
        Err(_) => None,
    }
}

fn starts_part(name: &[(usize, char)], place: usize) -> bool {
    let character = name[place].1;
    match place.checked_sub(1).map(|before| name[before].1) {
        None => true,
        Some(before) => {
            !before.is_alphanumeric() || before.is_lowercase() && character.is_uppercase()
        }
    }
}

fn characters(name: &str) -> Vec<(usize, char)> {
    name.char_indices().take(LONGEST_NAME).collect()
}

fn folded(character: char) -> char {
    character.to_lowercase().next().unwrap_or(character)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_start_is_better_than_a_part_and_a_part_better_than_letters() {
        for (typed, name, expected) in [
            ("", "status", Some(Fit::Start)),
            ("status", "Status", Some(Fit::Exact)),
            ("sta", "status", Some(Fit::Start)),
            ("pa", "placed_at", Some(Fit::PartStarts)),
            ("at", "placed_at", Some(Fit::PartStarts)),
            ("plat", "placed_at", Some(Fit::PartStarts)),
            ("cou", "customer_order_units", Some(Fit::PartStarts)),
            ("ld", "lineDone", Some(Fit::PartStarts)),
            ("ld", "line done", Some(Fit::PartStarts)),
            ("st", "settled_at", Some(Fit::Scattered)),
            ("pt", "placed_at", Some(Fit::Scattered)),
            ("ts", "status", Some(Fit::Scattered)),
            ("tz", "status", None),
            ("statuses", "status", None),
            ("É", "état", Some(Fit::Start)),
        ] {
            assert_eq!(Typed::new(typed).fit(name), expected, "{typed} in {name}");
        }
    }

    #[test]
    fn points_out_the_letters_that_were_found() {
        for (typed, name, expected) in [
            ("sta", "status", vec!["sta"]),
            ("pa", "placed_at", vec!["p", "a"]),
            ("plat", "placed_at", vec!["pl", "at"]),
            ("st", "settled_at", vec!["s", "t"]),
            ("ée", "é_était_e", vec!["é", "e"]),
            ("", "status", vec![]),
            ("z", "status", vec![]),
        ] {
            let ranges = Typed::new(typed).matched(name);
            let found: Vec<_> = ranges.into_iter().map(|range| &name[range]).collect();
            assert_eq!(found, expected, "{typed} in {name}");
        }
    }

    #[test]
    fn a_name_made_to_be_slow_is_not() {
        let name = "a_".repeat(1_000_000);
        let started = std::time::Instant::now();
        for _ in 0..1_000 {
            assert!(Typed::new(&"a".repeat(100)).fit(&name).is_some());
            assert!(Typed::new(&"a".repeat(101)).fit(&name).is_none());
        }
        assert!(started.elapsed().as_secs() < 20);
    }
}
