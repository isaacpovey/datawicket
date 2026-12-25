use std::sync::Arc;

use datawicket_core::value::Value;
use datawicket_js::{HostCall, HostError};
use mongodb::bson::Document;

use super::{
    arguments::{Arguments, call_text},
    methods::On,
    run::{OnError, Request, Run},
};
use crate::{catalog::Namespace, value::plain_name};

/// What a script calls its methods on.
#[derive(Clone)]
pub(super) struct Target {
    pub run: Arc<Run>,
    pub namespace: Namespace,
}

/// A call to a method, both as it reads and taken apart.
pub(super) struct Call {
    pub method: &'static str,
    /// Such as `find({ a: 1 })`.
    pub text: String,
    pub arguments: Arguments,
    /// Roughly how many bytes the text and the arguments take in memory.
    pub size: usize,
}

impl Call {
    pub(super) fn of(HostCall { method, arguments }: HostCall) -> Result<Self, HostError> {
        let text = call_text(method, &arguments)?;
        Ok(Self {
            method,
            size: text.len() + arguments.iter().map(Value::size).sum::<usize>(),
            text,
            arguments: Arguments::of(method, arguments),
        })
    }
}

impl Target {
    /// A script can keep any number of these, so the name must not be longer than one can be.
    pub(super) fn on(run: &Arc<Run>, namespace: Namespace) -> Result<Self, HostError> {
        if !namespace.fits() {
            return Err(On("a collection").wrong("cannot have a name this long"));
        }
        Ok(Self {
            run: Arc::clone(run),
            namespace,
        })
    }

    pub(super) fn collection(&self) -> &str {
        &self.namespace.collection
    }

    pub(super) fn request(&self, call: &Call, commands: Vec<Document>) -> Request {
        let on = self.namespace.in_shell(&self.run.default_database);
        Request {
            summary: format!("{} {}", call.method, plain_name(self.collection())),
            source: format!("{on}.{}", call.text),
            database: self.namespace.database.clone(),
            commands,
            on_error: OnError::Stop,
        }
    }
}

/// A document for the script, such as `{ acknowledged: true }`.
pub(super) fn document<const N: usize>(fields: [(&str, Value); N]) -> Value {
    let fields = fields.into_iter();
    Value::Document(
        fields
            .map(|(name, value)| (name.to_owned(), value))
            .collect(),
    )
}
