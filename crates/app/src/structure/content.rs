use datawicket_core::catalog::{ObjectDetail, ObjectKind, ObjectRef};
use gpui::SharedString;

use super::{
    facts::{Column, IndexFacts, columns, how_large, index_facts},
    schema::{SchemaField, schema_fields},
    words::line,
};

/// What the server says about an object.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Answer {
    pub detail: Option<ObjectDetail>,
    pub source: Option<String>,
}

/// The same, ready to show. Nothing in it is worked out again on each draw.
#[derive(Debug, Clone, PartialEq)]
pub struct Content {
    /// At least one. The first is shown first.
    pub pages: Vec<Page>,
    pub how_large: Option<SharedString>,
    pub fields: Fields,
    /// `None` when the server did not say.
    pub indexes: Option<Vec<IndexFacts>>,
    pub constraints: Vec<ConstraintFacts>,
    pub answer: Answer,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Fields {
    Declared(Vec<Column>),
    Sampled(Vec<SchemaField>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConstraintFacts {
    pub name: SharedString,
    pub definition: SharedString,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Page {
    /// Declared columns with the indexes below them.
    Structure,
    /// Fields from a sample.
    Schema,
    Indexes,
    Definition,
    Source,
}

impl Page {
    pub fn label(self) -> &'static str {
        match self {
            Self::Structure => "Structure",
            Self::Schema => "Schema",
            Self::Indexes => "Indexes",
            Self::Definition => "Definition",
            Self::Source => "Source",
        }
    }

    /// The others are a list.
    pub fn is_text(self) -> bool {
        match self {
            Self::Definition | Self::Source => true,
            Self::Structure | Self::Schema | Self::Indexes => false,
        }
    }
}

impl Content {
    /// Looks at every field and index, so it belongs on another thread than the one that draws.
    pub fn new(kind: ObjectKind, answer: Answer) -> Self {
        let pages = pages(kind, answer.detail.as_ref());
        let thing = match pages.contains(&Page::Schema) {
            true => "document",
            false => "row",
        };
        let Some(detail) = &answer.detail else {
            return Self {
                pages,
                how_large: None,
                fields: Fields::Declared(Vec::new()),
                indexes: None,
                constraints: Vec::new(),
                answer,
            };
        };
        let indexes = detail.indexes.as_ref();
        Self {
            how_large: how_large(detail, thing),
            fields: match pages.contains(&Page::Schema) {
                true => Fields::Sampled(schema_fields(detail)),
                false => Fields::Declared(columns(detail)),
            },
            pages,
            indexes: indexes.map(|it| it.iter().map(index_facts).collect()),
            constraints: detail
                .constraints
                .iter()
                .map(|it| ConstraintFacts {
                    name: line(&it.name),
                    definition: line(&it.definition),
                })
                .collect(),
            answer,
        }
    }

    pub fn first_page(&self) -> Page {
        self.pages.first().copied().unwrap_or(Page::Source)
    }

    pub fn detail(&self) -> Option<&ObjectDetail> {
        self.answer.detail.as_ref()
    }

    pub fn indexes(&self) -> &[IndexFacts] {
        self.indexes.as_deref().unwrap_or_default()
    }

    /// How many documents the fields come from.
    pub fn sampled(&self) -> Option<u64> {
        self.detail()?.sampled_documents
    }

    /// The table or collection that a field links to.
    pub fn points_to(&self, field: usize) -> Option<&ObjectRef> {
        match &self.fields {
            Fields::Declared(columns) => columns.get(field)?.points_to.as_ref(),
            Fields::Sampled(fields) => fields.get(field)?.points_to.as_ref(),
        }
    }
}

pub fn pages(kind: ObjectKind, detail: Option<&ObjectDetail>) -> Vec<Page> {
    match kind {
        ObjectKind::Table => vec![Page::Structure],
        ObjectKind::Collection => vec![Page::Schema, Page::Indexes],
        ObjectKind::View | ObjectKind::MaterializedView => match detail {
            Some(it) if it.sampled_documents.is_some() => vec![Page::Schema, Page::Definition],
            Some(it) if !it.fields.is_empty() => vec![Page::Structure, Page::Definition],
            Some(_) | None => vec![Page::Definition],
        },
        ObjectKind::Database | ObjectKind::Schema | ObjectKind::Function | ObjectKind::Type => {
            vec![Page::Source]
        }
    }
}
