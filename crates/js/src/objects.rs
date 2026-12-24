use std::{collections::HashMap, sync::Arc};

use datawicket_core::value::Value;

use crate::{
    error::ScriptError,
    host::{HostCall, HostClass, HostObject},
    limits::LIVE_OBJECT_LIMIT,
    wire::{Asked, Broken, Handle, Question, SentObject},
};

/// The host objects one script was given and still holds. Its program only knows their
/// numbers, and cannot name an object of another script.
#[derive(Default)]
pub(crate) struct HostObjects {
    last: u64,
    given: HashMap<Handle, Arc<dyn HostObject>>,
    /// Those the program knows, in the order they were sent.
    classes: Vec<&'static HostClass>,
}

impl HostObjects {
    pub fn give(&mut self, object: Arc<dyn HostObject>) -> Result<SentObject, ScriptError> {
        if self.given.len() == LIVE_OBJECT_LIMIT {
            return Err(ScriptError::OutOfMemory);
        }
        let class = object.class();
        let known = self
            .classes
            .iter()
            .position(|known| std::ptr::eq(*known, class));
        let sent = SentObject {
            handle: Handle(self.last),
            class: known.unwrap_or(self.classes.len()),
            definition: known.is_none().then_some(class),
        };
        self.classes.extend(sent.definition);
        self.last += 1;
        self.given.insert(sent.handle, object);
        Ok(sent)
    }

    pub fn take_back(&mut self, handle: Handle) -> Result<(), Broken> {
        self.given.remove(&handle).map(drop).ok_or(Broken)
    }

    pub fn get(&self, handle: Handle) -> Result<&dyn HostObject, Broken> {
        self.given
            .get(&handle)
            .map(|object| &**object)
            .ok_or(Broken)
    }

    /// Only what [`HostClass`] says a script can ask of that object.
    pub fn check(
        &self,
        handle: Handle,
        question: Question,
    ) -> Result<(&dyn HostObject, HostCall), Broken> {
        let object = self.get(handle)?;
        let class = object.class();
        let method = match (question.asked, question.arguments.as_slice()) {
            (Asked::Method(index), _) => class.methods.get(index).map(|method| method.name),
            (Asked::Member, [Value::Text(name)]) if name != "then" => class.member,
            (Asked::NextItem, []) => class.next_item,
            (Asked::Member | Asked::NextItem, _) => None,
        };
        let call = HostCall {
            method: method.ok_or(Broken)?,
            arguments: question.arguments,
        };
        Ok((object, call))
    }
}
