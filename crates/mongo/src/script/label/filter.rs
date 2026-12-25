use mongodb::bson::{Bson, Document};

use super::names::{DIFFERENT_EACH_TIME, STEADY_VARIABLES};

/// Whether a filter names a field. One that does not matches every document, or a random part of
/// them, or whatever its JavaScript likes. A filter that names a field can still match everything,
/// as in `{ _id: { $exists: true } }`.
pub(super) fn names_a_field(filter: &Document) -> bool {
    filter.iter().any(|(name, value)| match name.as_str() {
        "$and" | "$nor" => branches(value).any(is_limited),
        "$or" => branches(value).next().is_some() && branches(value).all(is_limited),
        "$expr" => reads_a_field(value),
        name => !name.starts_with('$'),
    })
}

fn branches(value: &Bson) -> impl Iterator<Item = &Bson> {
    value.as_array().into_iter().flatten()
}

fn is_limited(branch: &Bson) -> bool {
    branch.as_document().is_some_and(names_a_field)
}

/// `"$total"`, but not a variable such as `"$$NOW"`.
fn reads_a_field(expression: &Bson) -> bool {
    if let Some(text) = expression.as_str() {
        return text.starts_with('$') && !text.starts_with("$$");
    }
    if let Some(items) = expression.as_array() {
        return items.iter().any(reads_a_field);
    }
    computed_parts(expression).any(|(_, value)| reads_a_field(value))
}

fn computed_parts(expression: &Bson) -> impl Iterator<Item = (&String, &Bson)> {
    let parts = expression.as_document().into_iter().flatten();
    parts.filter(|(name, _)| !matches!(name.as_str(), "$const" | "$literal"))
}

/// Whether a filter can match other documents later, although nobody changed any: it asks for the
/// time, for a random value or for who is signed in.
pub(crate) fn may_match_others(filter: &Document) -> bool {
    filter.iter().any(|(name, value)| match name.as_str() {
        "$sampleRate" => true,
        "$expr" => may_differ(value),
        _ => has_filter_that_may(value),
    })
}

fn has_filter_that_may(value: &Bson) -> bool {
    match value.as_document() {
        Some(filter) => may_match_others(filter),
        None => branches(value).any(has_filter_that_may),
    }
}

/// Only for an expression. Elsewhere in a filter `"$$NOW"` is a text like any other.
fn may_differ(expression: &Bson) -> bool {
    if let Some(text) = expression.as_str() {
        return is_changing_variable(text);
    }
    branches(expression).any(may_differ)
        || computed_parts(expression)
            .any(|(name, value)| DIFFERENT_EACH_TIME.contains(&name.as_str()) || may_differ(value))
}

/// `"$$NOW"`. The names of the server's own variables start with a capital, which it refuses for
/// others. One that is not known here may be anything.
fn is_changing_variable(text: &str) -> bool {
    let name = text
        .strip_prefix("$$")
        .and_then(|path| path.split('.').next());
    name.is_some_and(|name| {
        name.starts_with(|first: char| first.is_ascii_uppercase())
            && !STEADY_VARIABLES.contains(&name)
    })
}
