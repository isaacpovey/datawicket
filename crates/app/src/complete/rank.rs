use std::{cmp::Reverse, collections::HashMap, ops::Range};

use super::{
    SuggestionKind,
    matching::{Fit, Typed},
};

/// Nobody scrolls further than this.
const MOST_SUGGESTIONS: usize = 200;

/// How often each name was used on this connection.
#[derive(Debug, Clone, Default)]
pub struct Usage {
    uses: HashMap<String, u32>,
}

impl Usage {
    pub fn add(&mut self, name: String) {
        *self.uses.entry(name).or_default() += 1;
    }

    fn of(&self, name: &str) -> u32 {
        self.uses.get(name).copied().unwrap_or(0)
    }
}

/// Something that may fit, before it is compared with what was typed.
pub trait Ranked {
    fn kind(&self) -> SuggestionKind;
    fn label(&self) -> &str;
    /// Where the name starts in the label, after what it belongs to or a quote.
    fn name_start(&self) -> usize;
    /// How long it counts as when others fit as well. `fitting` is its name or its whole label.
    fn length(&self, fitting: &str) -> usize;
}

/// The smallest goes first.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct Rank {
    group: Group,
    fit: Fit,
    kind: SuggestionKind,
    reach: Reach,
    /// The most used goes first.
    usage: Reverse<u32>,
    /// The shorter it is, the more of it was typed.
    length: usize,
    position: usize,
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum Reach {
    Direct,
    /// Only with its schema.
    OtherSchema,
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum Group {
    Answer,
    Exact,
    Name,
    Keyword,
}

/// Best first.
pub fn best<T: Ranked>(
    (offers, typed): (Vec<T>, &Typed),
    usage: &Usage,
) -> impl Iterator<Item = T> {
    let mut ranked: Vec<_> = offers
        .into_iter()
        .enumerate()
        .filter_map(|(position, offer)| {
            let rank = rank((&offer, position), typed, usage)?;
            Some((rank, offer))
        })
        .collect();
    ranked.sort_unstable_by(|(one, _), (other, _)| one.cmp(other));
    let best = ranked.into_iter().take(MOST_SUGGESTIONS);
    best.map(|(_, offer)| offer)
}

/// The parts of a label that were typed: in its name, or else in all of it.
pub fn matched((label, name_start): (&str, usize), typed: &Typed) -> Vec<Range<usize>> {
    let (start, name) = match typed.fit(&label[name_start..]) {
        Some(_) => (name_start, &label[name_start..]),
        None => (0, label),
    };
    let matched = typed.matched(name).into_iter();
    matched.map(|it| start + it.start..start + it.end).collect()
}

/// `None` when it is not what was typed.
fn rank<T: Ranked>((offer, position): (&T, usize), typed: &Typed, usage: &Usage) -> Option<Rank> {
    let (kind, label, start) = (offer.kind(), offer.label(), offer.name_start());
    let name = &label[start..];
    let fits = [name, label].map(|text| Some((typed.fit(text)?, text)));
    let (fit, fitting) = fits.into_iter().flatten().min_by_key(|(fit, _)| *fit)?;
    let group = match (kind, fit) {
        (SuggestionKind::Answer, _) => Group::Answer,
        (_, Fit::Exact) => Group::Exact,
        // Too many of these have the letters somewhere.
        (SuggestionKind::Function | SuggestionKind::Keyword, Fit::Scattered) => {
            return None;
        }
        (SuggestionKind::Keyword, _) => Group::Keyword,
        (SuggestionKind::Column | SuggestionKind::Table | SuggestionKind::Function, _) => {
            Group::Name
        }
    };
    let reach = match kind {
        SuggestionKind::Table if start > 0 => Reach::OtherSchema,
        SuggestionKind::Table
        | SuggestionKind::Answer
        | SuggestionKind::Column
        | SuggestionKind::Function
        | SuggestionKind::Keyword => Reach::Direct,
    };
    Some(Rank {
        group,
        fit,
        kind,
        reach,
        usage: Reverse(usage.of(name)),
        length: match kind {
            // Keywords are in a better order already.
            SuggestionKind::Keyword => 0,
            _ if typed.is_empty() => 0,
            SuggestionKind::Answer
            | SuggestionKind::Column
            | SuggestionKind::Table
            | SuggestionKind::Function => offer.length(fitting),
        },
        position,
    })
}
