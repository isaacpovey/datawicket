use std::collections::BTreeMap;

use datawicket_core::{
    catalog::{Field, PathKind, TypeShare},
    value::Value,
};
use mongodb::bson::{RawBsonRef, RawDocument, raw::RawElement, spec::ElementType};

use super::{
    example::{bytes, is_same, shortened},
    range::Range,
    seen::{Families, Seen},
    tally::{Documents, Place, Space},
};
use crate::value::to_value;

/// How many different values a field shows at most. With this many, there can be more.
pub const EXAMPLES: usize = 5;
/// More than are shown, to look for the documents they may point to.
const KEPT_EXAMPLES: usize = 10;
const ID: &str = "_id";
const NULL: &str = "null";
const ARRAY: &str = "array";

/// What one field holds.
#[derive(Default)]
pub(super) struct Values {
    seen: Seen,
    types: Types,
    in_arrays: Types,
    /// What a condition is compared with: the value, or each one in an array.
    families: Families,
    examples: Vec<Value>,
    range: Range,
    /// The ones it holds itself and the ones in its arrays.
    documents: Option<Box<Documents>>,
}

#[derive(Default)]
struct Types(BTreeMap<&'static str, u32>);

/// A field, with more of its values than are shown.
pub(in crate::catalog) struct Sampled {
    pub field: Field,
    pub values: Vec<Value>,
}

/// Where fields are, and with it the ones inside them.
pub(super) struct Path {
    pub names: Vec<String>,
    pub kind: PathKind,
}

impl Default for Path {
    fn default() -> Self {
        Self {
            names: vec![],
            kind: PathKind::OneField,
        }
    }
}

impl Values {
    pub(super) fn add(&mut self, element: &RawElement<'_>, mut place: Place<'_>) {
        self.seen.add(place.document);
        self.types.add(element.element_type());
        // Text that is not valid UTF-8 has a type but no value
        let Ok(value) = element.value() else { return };
        let Some(items) = value.as_array() else {
            self.families.add(element.element_type(), place.document);
            return self.add_value(value, place);
        };
        for item in items.iter_elements().map_while(Result::ok) {
            self.in_arrays.add(item.element_type());
            self.families.add(item.element_type(), place.document);
            if let Ok(value) = item.value() {
                self.add_value(value, place.again());
            }
        }
    }

    fn add_value(&mut self, value: RawBsonRef<'_>, place: Place<'_>) {
        if let Some(document) = value.as_document() {
            return self.add_document(document, place);
        }
        self.range.add(value);
        // The server looks for a path in arrays, but not in arrays inside those
        let is_example = !matches!(
            value,
            RawBsonRef::Array(_) | RawBsonRef::Null | RawBsonRef::Undefined
        );
        if is_example
            && self.examples.len() < KEPT_EXAMPLES
            && let Ok(value) = to_value(value)
        {
            self.keep(shortened(value), place.space);
        }
    }

    fn add_document(&mut self, document: &RawDocument, place: Place<'_>) {
        if !place.is_deepest() {
            let inside = Place {
                depth: place.depth + 1,
                ..place
            };
            let documents = self.documents.get_or_insert_default();
            documents.add(document, inside);
        }
    }

    fn keep(&mut self, example: Value, space: &mut Space) {
        let is_new = !self.examples.iter().any(|known| is_same(known, &example));
        if is_new && space.take(bytes(&example)) {
            self.examples.push(example);
        }
    }

    pub(super) fn merge(&mut self, other: Self) {
        self.seen.merge(&other.seen);
        self.families.merge(other.families);
        self.types.merge(other.types);
        self.in_arrays.merge(other.in_arrays);
        self.range.merge(&other.range);
        for example in other.examples {
            let is_new = !self.examples.iter().any(|known| is_same(known, &example));
            if is_new && self.examples.len() < KEPT_EXAMPLES {
                self.examples.push(example);
            }
        }
        if let Some(documents) = other.documents {
            self.documents.get_or_insert_default().merge(*documents);
        }
    }

    pub(super) fn into_fields(self, path: Path, documents: u32) -> Vec<Sampled> {
        let inside = self
            .documents
            .map(|inside| inside.into_fields(&path, documents))
            .unwrap_or_default();
        let shown = self.examples.iter().take(EXAMPLES).cloned().collect();
        let field = Field {
            in_primary_key: path.names == [ID],
            nullable: self.types.0.contains_key(NULL),
            types: self.types.shares(&self.in_arrays),
            path: path.names,
            path_kind: path.kind,
            default: None,
            presence: share(self.seen.count(), documents),
            mixed: self.families.mixed(documents),
            examples: shown,
            range: self.range.into_values(),
            allowed_values: vec![],
            comment: None,
        };
        let sampled = Sampled {
            field,
            values: self.examples,
        };
        [sampled].into_iter().chain(inside).collect()
    }
}

impl Types {
    fn add(&mut self, kind: ElementType) {
        *self.0.entry(type_name(kind)).or_default() += 1;
    }

    fn merge(&mut self, other: Self) {
        for (name, count) in other.0 {
            *self.0.entry(name).or_default() += count;
        }
    }

    fn count(&self) -> u32 {
        self.0.values().sum()
    }

    fn most_common_first(&self) -> Vec<(&'static str, u32)> {
        let mut types: Vec<_> = self.0.iter().map(|(name, count)| (*name, *count)).collect();
        types.sort_by_key(|(_, count)| std::cmp::Reverse(*count));
        types
    }

    fn shares(&self, in_arrays: &Self) -> Vec<TypeShare> {
        let all = self.count();
        let items: Vec<_> = in_arrays.most_common_first();
        let items: Vec<_> = items.iter().map(|(name, _)| *name).collect();
        let shares = self.most_common_first().into_iter().map(|(name, count)| {
            let name = match (name, items.as_slice()) {
                (ARRAY, [_, ..]) => format!("{ARRAY} of {}", items.join(" or ")),
                _ => name.to_owned(),
            };
            TypeShare {
                name,
                share: share(count, all),
            }
        });
        shares.collect()
    }
}

/// The names that a filter's `$type` takes.
pub(crate) fn type_name(kind: ElementType) -> &'static str {
    match kind {
        ElementType::Double => "double",
        ElementType::String => "string",
        ElementType::EmbeddedDocument => "object",
        ElementType::Array => ARRAY,
        ElementType::Binary => "binData",
        ElementType::Undefined => "undefined",
        ElementType::ObjectId => "objectId",
        ElementType::Boolean => "bool",
        ElementType::DateTime => "date",
        ElementType::Null => NULL,
        ElementType::RegularExpression => "regex",
        ElementType::DbPointer => "dbPointer",
        ElementType::JavaScriptCode => "javascript",
        ElementType::Symbol => "symbol",
        ElementType::JavaScriptCodeWithScope => "javascriptWithScope",
        ElementType::Int32 => "int",
        ElementType::Timestamp => "timestamp",
        ElementType::Int64 => "long",
        ElementType::Decimal128 => "decimal",
        ElementType::MaxKey => "maxKey",
        ElementType::MinKey => "minKey",
    }
}

pub(super) fn share(part: u32, of: u32) -> f64 {
    f64::from(part) / f64::from(of)
}
