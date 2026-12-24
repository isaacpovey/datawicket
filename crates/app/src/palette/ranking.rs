use std::ops::Range;

/// How well a name answers one of the words that were typed, best first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Fit {
    Exact,
    Prefix,
    WordStart,
    Inside,
    /// Only what stands in front of the name answers it, such as the schema.
    Around,
}

impl Fit {
    pub fn one_step_lower(self) -> Self {
        match self {
            Self::Exact => Self::Prefix,
            Self::Prefix => Self::WordStart,
            Self::WordStart | Self::Inside => Self::Inside,
            Self::Around => Self::Around,
        }
    }
}

/// How near the connection of a result is to what somebody is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Closeness {
    /// The connection of the tab in front, or none at all.
    Current,
    /// Counted from the one that was used last.
    Recent(usize),
    Rest,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    Object,
    Connection,
    Tab,
    Column,
    Function,
    SavedQuery,
    Run,
}

/// The smallest goes first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Rank {
    pub fit: Fit,
    pub closeness: Closeness,
    pub kind: Kind,
    /// Of the name. The shorter it is, the more of it was typed.
    pub length: usize,
}

/// Text to search, folded, and where in it the name starts.
#[derive(Debug, Clone, Copy)]
pub struct Candidate<'a> {
    pub folded: &'a str,
    pub name: usize,
}

/// A word that was typed.
#[derive(Debug, Clone, Copy)]
pub struct Wanted<'a> {
    pub word: &'a str,
    pub also_in: AlsoIn,
}

/// Where else a word was found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AlsoIn {
    Nowhere,
    /// So `orders staging` finds the orders in staging.
    ConnectionName,
}

/// In lower case, with every character where it was, so that a place in one is a place in the other.
pub fn folded(text: &str) -> String {
    text.chars()
        .map(|character| {
            let mut lower = character.to_lowercase();
            match (lower.next(), lower.next()) {
                (Some(one), None) if one.len_utf8() == character.len_utf8() => one,
                _ => character,
            }
        })
        .collect()
}

/// `None` when a word is missing, or when all of them are only in the name of the connection.
pub fn fit(wanted: &[Wanted<'_>], candidate: Candidate<'_>) -> Option<Fit> {
    let mut best = None;
    for Wanted { word, also_in } in wanted {
        let here = candidate
            .folded
            .match_indices(word)
            .map(|(start, _)| fit_at(candidate, start..start + word.len()))
            .min();
        match (here, also_in) {
            (Some(here), _) => best = Some(best.map_or(here, |best: Fit| best.min(here))),
            (None, AlsoIn::Nowhere) => return None,
            (None, AlsoIn::ConnectionName) => {}
        }
    }
    best
}

fn fit_at(Candidate { folded, name }: Candidate<'_>, found: Range<usize>) -> Fit {
    if found.end <= name {
        return Fit::Around;
    }
    let starts_word = folded[..found.start]
        .chars()
        .next_back()
        .is_none_or(|before| !before.is_alphanumeric());
    match (starts_word, found.start <= name, found.end == folded.len()) {
        (true, true, true) => Fit::Exact,
        (true, true, false) => Fit::Prefix,
        (true, false, _) => Fit::WordStart,
        (false, _, _) => Fit::Inside,
    }
}

/// The parts of a name to point out, in order and apart from each other.
pub fn matched(wanted: &[Wanted<'_>], name: &str) -> Vec<Range<usize>> {
    let folded = folded(name);
    let mut found: Vec<_> = wanted
        .iter()
        .filter_map(|wanted| {
            let start = folded.find(wanted.word)?;
            Some(start..start + wanted.word.len())
        })
        .collect();
    found.sort_by_key(|range| range.start);
    found
        .into_iter()
        .fold(Vec::new(), |mut apart: Vec<Range<usize>>, range| {
            match apart.last_mut() {
                Some(last) if range.start <= last.end => last.end = last.end.max(range.end),
                _ => apart.push(range),
            }
            apart
        })
}
