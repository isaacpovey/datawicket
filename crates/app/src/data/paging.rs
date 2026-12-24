use datawicket_core::browse::PageKey;

use crate::console::{count, grouped};

/// A browse that goes on for hours must not take all the memory there is.
const MOST_BYTES: usize = 128 * 1024 * 1024;

/// What comes after the rows that are here.
#[derive(Debug, Clone, PartialEq)]
pub enum Next {
    After(PageKey),
    End,
    /// There is more, but no key to ask for it with. A view is like that.
    OnlyFirst,
    /// There is more, but no room for it.
    Full,
}

impl Next {
    /// `held` is the size of all rows so far.
    pub fn of((next, held): (Option<PageKey>, usize)) -> Self {
        match next {
            None => Self::End,
            Some(key) if key.0.is_empty() => Self::OnlyFirst,
            Some(_) if held >= MOST_BYTES => Self::Full,
            Some(key) => Self::After(key),
        }
    }
}

/// How many rows there are in all.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Total {
    Unknown,
    About(u64),
    Exactly(u64),
}

/// What is said under the rows. `thing` is what one of them is called.
pub fn how_many((loaded, thing): (usize, &str), (next, total): (&Next, Total)) -> String {
    let loaded = u64::try_from(loaded).unwrap_or(u64::MAX);
    let shown = format!("1–{}", grouped(loaded));
    let first = match total {
        Total::Exactly(total) => {
            format!("Only the first {} of {}", grouped(loaded), grouped(total))
        }
        Total::About(_) | Total::Unknown => format!("Only the first {}", grouped(loaded)),
    };
    match (next, total) {
        (_, Total::Unknown | Total::About(_)) if loaded == 0 => format!("No {thing}s"),
        (Next::End, _) => count(loaded, thing),
        (Next::OnlyFirst, _) => {
            format!("{first}. There is no key to read further with.")
        }
        (Next::Full, _) => {
            format!("{first}, which is all there is room for. Filter to see others.")
        }
        (Next::After(_), Total::Exactly(total)) => format!("{shown} of {}", grouped(total)),
        // The estimate is older than some of the rows.
        (Next::After(_), Total::About(total)) if total > loaded => {
            format!("{shown} of about {}", grouped(total))
        }
        (Next::After(_), Total::About(_) | Total::Unknown) => format!("{shown} of more"),
    }
}

#[cfg(test)]
mod tests {
    use datawicket_core::value::Value;

    use super::*;

    #[test]
    fn a_page_says_whether_there_is_another() {
        let key = PageKey(vec![Value::Int32(200)]);
        for (next, held, expected) in [
            (None, 0, Next::End),
            (None, MOST_BYTES, Next::End),
            (Some(PageKey(vec![])), 0, Next::OnlyFirst),
            (Some(key.clone()), 0, Next::After(key.clone())),
            (Some(key), MOST_BYTES, Next::Full),
        ] {
            assert_eq!(Next::of((next, held)), expected);
        }
    }

    #[test]
    fn the_number_of_rows_never_claims_too_much() {
        let more = Next::After(PageKey(vec![Value::Int32(200)]));
        for (loaded, next, total, expected) in [
            (0, &Next::End, Total::About(5), "No rows"),
            (1, &Next::End, Total::About(5), "1 row"),
            (200, &more, Total::About(1_840), "1–200 of about 1,840"),
            (200, &more, Total::About(150), "1–200 of more"),
            (200, &more, Total::Unknown, "1–200 of more"),
            (1_200, &more, Total::Exactly(1_840), "1–1,200 of 1,840"),
        ] {
            assert_eq!(how_many((loaded, "row"), (next, total)), expected);
        }
        for next in [Next::OnlyFirst, Next::Full] {
            let estimated = how_many((200, "row"), (&next, Total::About(900)));
            assert!(estimated.starts_with("Only the first 200"));
            let counted = how_many((200, "row"), (&next, Total::Exactly(1_840)));
            assert!(counted.starts_with("Only the first 200 of 1,840"));
        }
    }
}
