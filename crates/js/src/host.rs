use std::sync::Arc;

use async_trait::async_trait;
use datawicket_core::{engine::EngineError, value::Value};

/// Something the host puts in a script's global scope.
pub enum Global {
    Object {
        name: &'static str,
        object: Arc<dyn HostObject>,
    },
    /// Makes every method of the object a global function.
    Functions(Arc<dyn HostObject>),
}

/// An object a script can hold and call. It is dropped when the script lets go of it.
#[async_trait]
pub trait HostObject: Send + Sync {
    fn class(&self) -> &'static HostClass;

    /// Dropped before it finishes when the script is cancelled or runs out of time.
    /// No call starts after that.
    async fn call(&self, call: HostCall) -> Result<Reply, HostError>;
}

#[derive(Debug, PartialEq, Eq)]
pub struct HostClass {
    pub name: &'static str,
    pub methods: &'static [Method],
    /// Called with the name of any property that is not a method, so `shop.orders`
    /// can mean `shop.table("orders")`. Never called with `then`, which `await` asks for.
    pub member: Option<&'static str>,
    /// Called with no arguments for the next item, until it replies [`Reply::Undefined`].
    /// Gives the class `for … of`, `forEach` and `map`.
    pub next_item: Option<&'static str>,
    /// Called with no arguments when the script's last expression is one of these.
    /// Its reply becomes the result.
    pub result: Option<&'static str>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Method {
    pub name: &'static str,
    /// Used to name a bad argument, as in `filter._id is undefined`.
    pub parameters: &'static [&'static str],
}

/// What every class with a [`HostClass::next_item`] has besides its own methods.
pub const ITERATION_METHODS: [Method; 2] = [FOR_EACH, MAP];
pub(crate) const FOR_EACH: Method = Method {
    name: "forEach",
    parameters: &["visit"],
};
pub(crate) const MAP: Method = Method {
    name: "map",
    parameters: &["change"],
};

#[derive(Debug, Clone, PartialEq)]
pub struct HostCall {
    pub method: &'static str,
    pub arguments: Vec<Value>,
}

pub enum Reply {
    Value(Value),
    /// Only for [`HostClass::result`]: some items of a list, which can be empty. The method is
    /// called again for the next ones, once the reader has taken these, until it replies
    /// [`Self::Undefined`].
    Part(Vec<Value>),
    Object(Arc<dyn HostObject>),
    Undefined,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostError {
    /// Becomes a JavaScript error, which the script may catch.
    Throw(String),
    /// Ends the script. It cannot be caught.
    Stop(EngineError),
}
