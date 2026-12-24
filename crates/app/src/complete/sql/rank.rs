use datawicket_postgres::written_name;

use super::{
    offer::{Offer, SubjectOf, Writes},
    word::WordAtCursor,
};
use crate::complete::{
    Insertion, Suggestion, SuggestionKind,
    matching::Typed,
    rank::{self, Ranked, Usage, matched},
};

impl Ranked for Offer<'_> {
    fn kind(&self) -> SuggestionKind {
        self.kind
    }

    fn label(&self) -> &str {
        &self.label
    }

    fn name_start(&self) -> usize {
        self.name
    }

    fn length(&self, _: &str) -> usize {
        self.label.len() - self.name
    }
}

/// Best first.
pub fn best(offers: Vec<Offer<'_>>, word: &WordAtCursor, usage: &Usage) -> Vec<Suggestion> {
    let typed = Typed::new(&word.typed);
    rank::best((offers, &typed), usage)
        .filter_map(|offer| suggestion(offer, word, &typed))
        .collect()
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
    Some(Suggestion {
        kind: offer.kind,
        matched: matched((&label, offer.name), typed),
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
