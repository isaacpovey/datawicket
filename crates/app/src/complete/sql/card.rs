use datawicket_core::catalog::{Field, IndexKey, ObjectDetail, ObjectRef};

use super::{
    catalog::{Catalog, Function, Table},
    offer::short_type,
};
use crate::complete::{
    Subject,
    card::{Card, Part, listed},
};

/// How many ways to call a function are shown.
const MOST_SIGNATURES: usize = 4;

/// What a card says that is not in the catalog.
pub struct TableDetail {
    comment: Option<String>,
    indexes: Vec<IndexNames>,
}

struct IndexNames {
    name: String,
    columns: Vec<String>,
}

impl TableDetail {
    pub fn new(detail: ObjectDetail) -> Self {
        let indexes = detail.indexes.into_iter().flatten();
        let column = |key| match key {
            IndexKey::Field(column) => Some(column),
            IndexKey::Expression | IndexKey::Text(_) | IndexKey::Wildcard { .. } => None,
        };
        Self {
            comment: detail.comment,
            indexes: indexes
                .map(|index| IndexNames {
                    name: index.name,
                    columns: index.keys.into_iter().filter_map(column).collect(),
                })
                .collect(),
        }
    }
}

/// `None` when it is not in the catalog any more. The detail can come later.
pub fn card(
    subject: &Subject,
    (catalog, detail): (&Catalog, Option<&TableDetail>),
) -> Option<Card> {
    match subject {
        Subject::Table(object) => Some(of_table(find(catalog, object)?, detail)),
        Subject::Column { table, name } => {
            let table = find(catalog, table)?;
            let mut fields = table.object.fields.iter();
            let field = fields.find(|field| field.path.last() == Some(name))?;
            Some(of_column((table, field), detail))
        }
        Subject::Function(name) => Some(of_function(catalog.function(name)?)),
    }
}

fn find<'a>(catalog: &'a Catalog, object: &ObjectRef) -> Option<&'a Table> {
    catalog.find(&object.path)
}

fn of_table(table: &Table, detail: Option<&TableDetail>) -> Card {
    let indexes = detail.map_or(&[][..], |detail| &detail.indexes);
    let columns = match table.object.fields.len() {
        1 => "1 column".to_owned(),
        many => format!("{many} columns"),
    };
    let comment = detail.and_then(|detail| detail.comment.as_deref());
    let size = if indexes.is_empty() {
        Part::words(&columns)
    } else {
        Part {
            words: format!("{columns}, indexed by"),
            code: listed(indexes.iter().map(|index| &*index.name)),
        }
    };
    Card {
        title: table.names.join("."),
        kind: table.kind().to_owned(),
        parts: [size].into_iter().chain(comment.map(Part::words)).collect(),
    }
}

fn of_column((table, field): (&Table, &Field), detail: Option<&TableDetail>) -> Card {
    let name = field.path.concat();
    let indexes = detail.map_or(&[][..], |detail| &detail.indexes);
    let indexes: Vec<_> = indexes
        .iter()
        .filter(|index| index.columns.contains(&name))
        .map(|index| &*index.name)
        .collect();
    let rule = match field {
        Field {
            in_primary_key: true,
            ..
        } => "Primary key",
        Field { nullable: true, .. } => "Can be null",
        Field {
            nullable: false, ..
        } => "Not null",
    };
    let rule = if indexes.is_empty() {
        Part::words(rule)
    } else {
        Part {
            words: format!("{rule}, indexed by"),
            code: listed(indexes.into_iter()),
        }
    };
    let labels = field.allowed_values.iter().map(String::as_str);
    let labels = (labels.len() > 0).then(|| Part {
        code: listed(labels),
        ..Part::default()
    });
    let comment = field.comment.as_deref().map(Part::words);
    Card {
        title: format!("{}.{name}", table.name()),
        kind: short_type(field).into_owned(),
        parts: [rule].into_iter().chain(labels).chain(comment).collect(),
    }
}

fn of_function(function: &Function) -> Card {
    let signatures = function.signatures.iter().take(MOST_SIGNATURES);
    let left = function.signatures.len().saturating_sub(MOST_SIGNATURES);
    let left = (left > 0).then(|| Part::words(&format!("And {left} more")));
    Card {
        title: function.name.clone(),
        kind: "function".to_owned(),
        parts: signatures
            .map(|it| Part::code(&format!("({}) → {}", it.arguments, it.returns)))
            .chain(left)
            .collect(),
    }
}
