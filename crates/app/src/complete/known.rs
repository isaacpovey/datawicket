use std::sync::Arc;

use datawicket_core::{catalog::CompletionData, engine::Language};

use super::{Answer, Subject, card::Card, mongo, rank::Usage, sql};

/// The names on a connection, in the way that its language needs them.
#[derive(Clone)]
pub enum Known {
    Sql(Arc<sql::Catalog>),
    Script {
        catalog: Arc<mongo::Catalog>,
        samples: Arc<mongo::Samples>,
    },
}

/// Where in which text.
#[derive(Clone, Copy)]
pub struct Cursor<'a> {
    pub text: &'a str,
    /// In bytes.
    pub offset: usize,
    /// The one that a run starts in. Empty where a connection has only one.
    pub database: &'a str,
}

/// Without a connection there is only the language.
impl Default for Known {
    fn default() -> Self {
        Self::Sql(Arc::default())
    }
}

impl Known {
    /// Takes a while when there are many names.
    pub fn new(found: CompletionData, language: Language) -> Self {
        match language {
            Language::Sql => Self::Sql(Arc::new(sql::Catalog::new(found))),
            Language::JavaScript => Self::Script {
                catalog: Arc::new(mongo::Catalog::new(found)),
                samples: Arc::default(),
            },
        }
    }

    /// Can take a few milliseconds. Never call it on the UI thread.
    pub fn complete(&self, cursor: Cursor<'_>, usage: &Usage) -> Answer {
        let Cursor {
            text,
            offset,
            database,
        } = cursor;
        match self {
            Self::Sql(catalog) => Answer {
                suggestions: sql::complete(sql::CompleteRequest {
                    text,
                    cursor: offset,
                    catalog,
                    usage,
                }),
                ..Answer::default()
            },
            Self::Script { catalog, samples } => mongo::complete(mongo::CompleteRequest {
                text,
                cursor: offset,
                catalog,
                samples,
                database,
                usage,
            }),
        }
    }

    pub fn card(&self, subject: &Subject, detail: Option<&sql::TableDetail>) -> Option<Card> {
        match self {
            Self::Sql(catalog) => sql::card(subject, (catalog, detail)),
            Self::Script { .. } => None,
        }
    }
}

pub fn count_uses(source: &str, (language, usage): (Language, &mut Usage)) {
    match language {
        Language::Sql => sql::count_uses(source, usage),
        Language::JavaScript => mongo::count_uses(source, usage),
    }
}
