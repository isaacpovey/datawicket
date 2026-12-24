//! Puts data into an answer, up to what fits.

use std::fmt;

use datawicket_core::{
    text::{escape_controls, write_json, write_text},
    value::Value,
};
use datawicket_mongo::to_extended_json;
use serde::Serialize;
use serde_json::{
    Error,
    value::{RawValue, to_raw_value},
};

use super::quotes::Quotes;

/// About what an agent can take in, for all data of one answer. The broker's own limit is on what
/// values take in memory, and as text they can be much longer.
pub(super) const MOST_BYTES: usize = 100 * 1024;
/// For the names of the fields around what is put in.
const FRAME: usize = 1024;
/// A comment or a message can hold a whole document.
pub(super) const LONGEST_TEXT: usize = 2000;

/// What is left for data in one answer.
pub(super) struct Room {
    left: usize,
    /// Once something did not fit, nothing after it is taken either, so there is never a gap.
    pub is_cut: bool,
}

impl Room {
    pub(super) fn new() -> Self {
        Self {
            left: MOST_BYTES - FRAME,
            is_cut: false,
        }
    }

    pub(super) fn take(&mut self, json: Box<RawValue>) -> Option<Box<RawValue>> {
        // One more for the comma.
        let left = self.left.checked_sub(length(&json) + 1);
        self.is_cut |= left.is_none();
        self.left = left?;
        (!self.is_cut).then_some(json)
    }

    /// For what is shown whatever else there is, and is short.
    pub(super) fn reserve(&mut self, item: &impl Serialize) -> Result<(), Error> {
        let left = self.left.checked_sub(length(&to_raw_value(item)?));
        self.is_cut |= left.is_none();
        self.left = left.unwrap_or(0);
        Ok(())
    }

    pub(super) fn fill(
        &mut self,
        items: impl IntoIterator<Item = Result<Box<RawValue>, Error>>,
    ) -> Result<Vec<Box<RawValue>>, Error> {
        let mut kept = vec![];
        for item in items {
            let Some(item) = self.take(item?) else {
                break;
            };
            kept.push(item);
        }
        Ok(kept)
    }
}

/// In the answer.
fn length(json: &RawValue) -> usize {
    escape_controls(json.get()).len()
}

pub(super) fn row(values: &[Value]) -> Result<Box<RawValue>, Error> {
    let values: Result<Vec<_>, _> = values.iter().map(sql_value).collect();
    to_raw_value(&values?)
}

fn sql_value(value: &Value) -> Result<Box<RawValue>, Error> {
    let json = written(|out| write_json(out, value));
    checked((json, value))
}

/// Extended JSON tells an id from a text, so that it can be used in the next query.
pub(super) fn document_value(value: &Value) -> Result<Box<RawValue>, Error> {
    checked((to_extended_json(value), value))
}

/// Some values are JSON that came from the server as text. One that is not would end the list it
/// is in, and what follows could pass for something the app said.
fn checked((json, value): (String, &Value)) -> Result<Box<RawValue>, Error> {
    match RawValue::from_string(json) {
        Ok(json) => RawValue::from_string(on_one_line(json.get())),
        Err(_) => to_raw_value(&written(|out| write_text(out, value))),
    }
}

/// A server can keep the line breaks of JSON, and then a text in it could stand alone, as if the
/// app said it.
fn on_one_line(json: &str) -> String {
    let mut quotes = Quotes::default();
    let is_kept =
        |letter: &char| !(quotes.are_closed_before(*letter) && letter.is_ascii_whitespace());
    json.chars().filter(is_kept).collect()
}

pub(super) fn cut((text, bytes): (&str, usize)) -> String {
    match text.floor_char_boundary(bytes) {
        end if end < text.len() => format!("{}…", &text[..end]),
        _ => text.to_owned(),
    }
}

fn written(write: impl FnOnce(&mut String) -> fmt::Result) -> String {
    let mut text = String::new();
    // A `String` takes everything that is written to it.
    write(&mut text).unwrap_or(());
    text
}
