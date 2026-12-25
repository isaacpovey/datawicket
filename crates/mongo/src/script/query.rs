use datawicket_js::HostError;
use mongodb::bson::{Bson, Document, doc};
use tokio::sync::OwnedSemaphorePermit;

use super::{
    arguments::Given,
    run::{OnError, Request},
    target::Call,
};
use crate::value::plain_name;

/// What a cursor will ask, until it is first read.
pub(super) struct Query {
    /// The collection, or the database when there is none.
    pub on: String,
    pub method: &'static str,
    pub source: String,
    pub database: String,
    pub command: Document,
    /// What this takes of the run's memory.
    pub room: OwnedSemaphorePermit,
}

impl Query {
    pub(super) fn is_find(&self) -> bool {
        self.command.contains_key("find")
    }

    /// The same question asked in another way.
    pub(super) fn request(&self, method: &str, command: Document) -> Request {
        Request {
            summary: format!("{method} {}", plain_name(&self.on)),
            source: self.source.clone(),
            database: self.database.clone(),
            commands: vec![command],
            on_error: OnError::Stop,
        }
    }

    pub(super) fn set(&mut self, call: &mut Call) -> Result<(), HostError> {
        let arguments = &mut call.arguments;
        let value: Bson = match call.method {
            "sort" | "project" | "projection" | "collation" => arguments.document("it")?.into(),
            "hint" => arguments.required("an index")?,
            _ => arguments.whole_number("it")?.into(),
        };
        arguments.end()?;
        match call.method {
            "batchSize" if !self.is_find() => {
                self.command.insert("cursor", doc! { "batchSize": value });
            }
            "sort" | "limit" | "skip" | "project" | "projection" if !self.is_find() => {
                return Err(arguments.wrong("does not work here. Add a stage to the pipeline"));
            }
            "project" => {
                self.command.insert("projection", value);
            }
            name => {
                self.command.insert(name, value);
            }
        }
        self.source = format!("{}.{}", self.source, call.text);
        Ok(())
    }

    /// A batch size of the script stays. Otherwise one more says whether there are others.
    pub(super) fn ask_for_no_more_than(&mut self, rows: usize) {
        let batch = i32::try_from(rows.saturating_add(1)).unwrap_or(i32::MAX);
        let place = match self.is_find() {
            true => Some(&mut self.command),
            false => self.command.get_document_mut("cursor").ok(),
        };
        if let Some(place) = place {
            place.entry("batchSize").or_insert_with(|| batch.into());
        }
    }
}
