use datawicket_core::value::Value;
use datawicket_js::HostError;
use mongodb::bson::{Bson, Document};

use crate::value::{ValueError, to_bson, to_shell_text};

/// The arguments of one call to a method, taken in order.
pub(super) struct Arguments {
    method: &'static str,
    left: std::vec::IntoIter<Value>,
}

/// The options of one call. Every option has to be taken, or it would be ignored.
#[derive(Clone)]
pub(super) struct Options {
    method: &'static str,
    left: Document,
}

impl Arguments {
    pub(super) fn of(method: &'static str, values: Vec<Value>) -> Self {
        Self {
            method,
            left: values.into_iter(),
        }
    }

    /// `null` counts as left out.
    pub(super) fn optional(&mut self) -> Result<Option<Bson>, HostError> {
        let value = self.left.next().filter(|value| *value != Value::Null);
        value
            .map(|value| to_bson(&value).map_err(|error| self.unfit(&error)))
            .transpose()
    }

    pub(super) fn required(&mut self, name: &str) -> Result<Bson, HostError> {
        self.optional()?
            .ok_or_else(|| self.wrong(&format!("needs {name}")))
    }

    pub(super) fn document(&mut self, name: &str) -> Result<Document, HostError> {
        let Bson::Document(document) = self.required(name)? else {
            return Err(self.wrong(&format!("needs an object as {name}")));
        };
        Ok(document)
    }

    /// Only a filter that is left out matches everything. `null` is more often a mistake.
    pub(super) fn filter_or_all(&mut self) -> Result<Document, HostError> {
        match self.left.len() {
            0 => Ok(Document::new()),
            _ => self.document("filter"),
        }
    }

    pub(super) fn text(&mut self, name: &str) -> Result<String, HostError> {
        let Bson::String(text) = self.required(name)? else {
            return Err(self.wrong(&format!("needs text as {name}")));
        };
        Ok(text)
    }

    pub(super) fn array(&mut self, name: &str) -> Result<Vec<Bson>, HostError> {
        let Bson::Array(items) = self.required(name)? else {
            return Err(self.wrong(&format!("needs an array as {name}")));
        };
        Ok(items)
    }

    pub(super) fn whole_number(&mut self, name: &str) -> Result<i64, HostError> {
        let number = self.required(name)?;
        let whole = number.as_i64().or(number.as_i32().map(i64::from));
        whole
            .filter(|number| *number >= 0)
            .ok_or_else(|| self.wrong(&format!("needs a whole number from 0 as {name}")))
    }

    /// The options, which come last.
    pub(super) fn options(&mut self) -> Result<Options, HostError> {
        let options = self.optional()?.unwrap_or_else(|| Document::new().into());
        let Bson::Document(left) = options else {
            return Err(self.wrong("needs an object as options"));
        };
        self.end()?;
        Ok(Options::of(self.method, left))
    }

    pub(super) fn has_more(&self) -> bool {
        self.left.len() > 0
    }

    pub(super) fn end(&self) -> Result<(), HostError> {
        match self.left.len() {
            0 => Ok(()),
            _ => Err(self.wrong("got more arguments than it takes")),
        }
    }

    pub(super) fn wrong(&self, what: &str) -> HostError {
        wrong(self.method, what)
    }

    fn unfit(&self, error: &ValueError) -> HostError {
        self.wrong(&error.to_string())
    }
}

impl Options {
    pub(super) fn of(method: &'static str, left: Document) -> Self {
        Self { method, left }
    }

    pub(super) fn required(&mut self, name: &str) -> Result<Bson, HostError> {
        self.left
            .remove(name)
            .ok_or_else(|| self.wrong(&format!("needs {name}")))
    }

    pub(super) fn document(&mut self, name: &str) -> Result<Document, HostError> {
        let Bson::Document(document) = self.required(name)? else {
            return Err(self.wrong(&format!("needs an object as {name}")));
        };
        Ok(document)
    }

    /// The ones with these names, ready to go into a command.
    pub(super) fn take(&mut self, names: &[&str]) -> Document {
        names
            .iter()
            .filter_map(|name| Some(((*name).to_owned(), self.left.remove(name)?)))
            .collect()
    }

    pub(super) fn flag(&mut self, name: &str) -> Result<Option<bool>, HostError> {
        let Some(value) = self.left.remove(name) else {
            return Ok(None);
        };
        match value.as_bool() {
            Some(flag) => Ok(Some(flag)),
            None => Err(self.wrong(&format!("needs true or false as {name}"))),
        }
    }

    pub(super) fn wrong(&self, what: &str) -> HostError {
        wrong(self.method, what)
    }

    pub(super) fn end(self) -> Result<(), HostError> {
        match self.left.keys().next() {
            None => Ok(()),
            Some(name) => Err(self.wrong(&format!("has no option {name}"))),
        }
    }
}

pub(super) fn wrong(method: &str, what: &str) -> HostError {
    HostError::Throw(format!("{method} {what}"))
}

/// The call as somebody would type it, such as `find({ a: 1 })`.
pub(super) fn call_text(method: &str, arguments: &[Value]) -> Result<String, HostError> {
    let arguments = arguments
        .iter()
        .map(to_shell_text)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| wrong(method, &error.to_string()))?;
    Ok(format!("{method}({})", arguments.join(", ")))
}
