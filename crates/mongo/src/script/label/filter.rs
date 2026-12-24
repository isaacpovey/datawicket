use mongodb::bson::{Bson, Document};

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
    let parts = expression.as_document().into_iter().flatten();
    parts
        .filter(|(name, _)| !matches!(name.as_str(), "$const" | "$literal"))
        .any(|(_, value)| reads_a_field(value))
}
