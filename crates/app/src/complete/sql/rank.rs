use std::cmp::Reverse;

use datawicket_postgres::written_name;

use super::{
    Usage,
    offer::{Offer, SubjectOf, Writes},
    word::WordAtCursor,
};
use crate::complete::{
    Insertion, Suggestion, SuggestionKind,
    matching::{Fit, Typed},
};

/// Nobody scrolls further than this.
const MOST_SUGGESTIONS: usize = 200;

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
pub fn best(offers: Vec<Offer<'_>>, word: &WordAtCursor, usage: &Usage) -> Vec<Suggestion> {
    let typed = Typed::new(&word.typed);
    let mut ranked: Vec<_> = offers
        .into_iter()
        .enumerate()
        .filter_map(|(position, offer)| {
            let rank = rank((&offer, position), &typed, usage)?;
            Some((rank, offer))
        })
        .collect();
    ranked.sort_unstable_by(|(one, _), (other, _)| one.cmp(other));
    ranked
        .into_iter()
        .take(MOST_SUGGESTIONS)
        .filter_map(|(_, offer)| suggestion(offer, word, &typed))
        .collect()
}

/// `None` when it is not what was typed.
fn rank((offer, position): (&Offer<'_>, usize), typed: &Typed, usage: &Usage) -> Option<Rank> {
    let name = &offer.label[offer.name..];
    let fits = [typed.fit(name), typed.fit(&offer.label)];
    let fit = fits.into_iter().flatten().min()?;
    let group = match (offer.kind, fit) {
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
    let reach = match offer.kind {
        SuggestionKind::Table if offer.name > 0 => Reach::OtherSchema,
        SuggestionKind::Table
        | SuggestionKind::Answer
        | SuggestionKind::Column
        | SuggestionKind::Function
        | SuggestionKind::Keyword => Reach::Direct,
    };
    Some(Rank {
        group,
        fit,
        kind: offer.kind,
        reach,
        usage: Reverse(usage.of(name)),
        length: match offer.kind {
            // Keywords are in a better order already.
            SuggestionKind::Keyword => 0,
            _ if typed.is_empty() => 0,
            SuggestionKind::Answer
            | SuggestionKind::Column
            | SuggestionKind::Table
            | SuggestionKind::Function => name.len(),
        },
        position,
    })
}

/// `None` when its name cannot be written.
fn suggestion(offer: Offer<'_>, word: &WordAtCursor, typed: &Typed) -> Option<Suggestion> {
    let shouts =
        word.typed.chars().any(char::is_uppercase) && !word.typed.chars().any(char::is_lowercase);
    let label = match offer.kind {
        SuggestionKind::Keyword if shouts => offer.label.to_uppercase(),
        SuggestionKind::Keyword
        | SuggestionKind::Answer
        | SuggestionKind::Column
        | SuggestionKind::Table
        | SuggestionKind::Function => offer.label.into_owned(),
    };
    let (text, inside) = match offer.writes {
        Writes::Label => (label.clone(), 0),
        Writes::Names(names) => {
            let names: Option<Vec<_>> = names.iter().map(|name| written_name(name)).collect();
            (names?.join("."), 0)
        }
        Writes::Call(function) if word.is_called => (function.name.clone(), 0),
        Writes::Call(function) => {
            let takes_none = function.signatures.iter().all(|it| it.arguments.is_empty());
            (
                format!("{}()", function.name),
                if takes_none { 0 } else { 1 },
            )
        }
    };
    let (start, name) = match typed.fit(&label[offer.name..]) {
        Some(_) => (offer.name, &label[offer.name..]),
        None => (0, &*label),
    };
    let matched = typed.matched(name).into_iter();
    Some(Suggestion {
        kind: offer.kind,
        matched: matched.map(|it| start + it.start..start + it.end).collect(),
        detail: offer.detail.into_owned(),
        inserts: Insertion {
            replaces: word.replaces.clone(),
            cursor: text.len() - inside,
            text,
        },
        subject: offer.subject.map(SubjectOf::owned),
        label,
    })
}
