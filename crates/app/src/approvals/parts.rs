//! What a request shows, from top to bottom.

use datawicket_runtime::{
    AskedOperation, Extent, Known, OperationPreview, PendingApproval, Sample,
};
use gpui::SharedString;

use super::{
    preview_table::kind_of,
    request::Place,
    request_view::dangers,
    titles::{Listing, while_it_ran},
    words::plain,
};
use crate::{
    agents::{in_order, shortened},
    console::grouped,
};

/// Of an operation that a script sent and that is listed because it needs the approval.
const LONGEST_OPERATION: usize = 1_000;

/// Only those in view are drawn, because a request can have a thousand operations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Part {
    Heading,
    Ending,
    Source,
    Facts,
    /// What is known about a script as a whole.
    Script,
    Title(SharedString),
    /// The place of the operation in the question, here and below.
    Operation(usize),
    Preview(usize),
    Link,
}

pub fn parts((question, place): (&PendingApproval, Place)) -> Vec<Part> {
    let operations = &question.operations;
    let known = operations.iter().enumerate();
    let known = known.filter(|(_, asked)| asked.known == Known::FromTheSource);
    let known: Vec<_> = known.map(|(place, _)| place).collect();
    let listed = match (known.as_slice(), Listing::of(question)) {
        // The title and the facts are about the only one.
        ([] | [_], Listing::Everything) | ([], Listing::Guess) => vec![],
        (all, Listing::Everything) => {
            let count = u64::try_from(all.len()).unwrap_or(u64::MAX);
            let title = format!("It runs {} statements, in this order", grouped(count));
            group((title, all))
        }
        ([_script, named @ ..], Listing::Guess) => {
            let named = group(("The script names these changes", named));
            [vec![Part::Script], named].concat()
        }
    };
    let (found, needed) = while_it_ran((operations, question.moment));
    let previews = operations.iter().enumerate();
    let previews = previews.filter(|(_, asked)| has_preview((asked, place)));
    let link = match place {
        Place::Page => vec![],
        Place::SmallWindow => vec![Part::Link],
    };
    [
        vec![Part::Heading, Part::Source, Part::Facts],
        listed,
        group(("While it ran, it also came to this", &found)),
        group((
            "This is what it needs your approval for now",
            needed.as_slice(),
        )),
        previews.map(|(place, _)| Part::Preview(place)).collect(),
        link,
    ]
    .concat()
}

/// In place of the question, once it is over.
pub fn parts_at_the_end() -> Vec<Part> {
    vec![Part::Heading, Part::Ending, Part::Source]
}

fn group((title, operations): (impl Into<SharedString>, &[usize])) -> Vec<Part> {
    if operations.is_empty() {
        return vec![];
    }
    let operations = operations.iter().copied().map(Part::Operation);
    [Part::Title(title.into())]
        .into_iter()
        .chain(operations)
        .collect()
}

/// The small window has no room for the rows.
fn has_preview((asked, place): (&AskedOperation, Place)) -> bool {
    let OperationPreview::Ready(counted) = &asked.preview else {
        return false;
    };
    match (counted.sample, place) {
        (Sample::TooLarge, Place::Page | Place::SmallWindow) => true,
        (Sample::Shown, Place::Page) => {
            kind_of((&asked.operation.summary, &counted.preview)).is_some()
        }
        (Sample::Shown, Place::SmallWindow) => false,
    }
}

/// What the list says about an operation. Made once, because the source can be long.
pub struct OperationText {
    pub summary: SharedString,
    /// Only of what a script sent. The rest is in the source of the request.
    pub source: Option<SharedString>,
    pub missing: Option<&'static str>,
    pub dangers: Vec<&'static str>,
}

impl OperationText {
    pub fn of(asked: &AskedOperation) -> Self {
        let operation = &asked.operation;
        let whole = match asked.known {
            Known::FromTheSource => None,
            Known::FromRunningIt => Some(in_order(&operation.source)),
        };
        let shown = whole
            .as_deref()
            .map(|whole| shortened(whole, LONGEST_OPERATION));
        let missing = match asked.extent {
            Extent::Cut => {
                Some("It is longer than what is shown here, so nobody can say all it does.")
            }
            Extent::Whole | Extent::Named => {
                (shown != whole).then_some("Only its start and its end are shown here.")
            }
        };
        Self {
            summary: plain(&operation.summary).into(),
            source: shown.map(Into::into),
            missing,
            dangers: dangers(&operation.traits).collect(),
        }
    }
}
