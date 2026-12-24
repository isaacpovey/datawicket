use datawicket_js::{HostError, Method};
use mongodb::bson::{Bson, Document};

pub(super) const fn method(name: &'static str, parameters: &'static [&'static str]) -> Method {
    Method { name, parameters }
}

/// The method, or another part of a script, that an error is about.
pub(super) struct On<'a>(pub &'a str);

impl On<'_> {
    pub(super) fn wrong(self, what: &str) -> HostError {
        HostError::Throw(format!("{} {what}", self.0))
    }

    pub(super) fn object(self, name: &str, given: Bson) -> Result<Document, HostError> {
        let Bson::Document(document) = given else {
            return Err(self.wrong(&format!("needs an object as {name}")));
        };
        Ok(document)
    }

    /// For a method that mongosh has and a script here cannot use. `instead` may be empty.
    pub(super) fn unsupported(self, instead: &str) -> HostError {
        let message = format!("{} is not supported. {instead}", self.0);
        HostError::Throw(message.trim_end().to_owned())
    }
}
