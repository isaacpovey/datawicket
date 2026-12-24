use std::cell::RefCell;

use rquickjs::{JsLifetime, Value as JsValue};

/// Promises that failed with nothing waiting for them. Without this, an error in an async
/// call that is not awaited would pass for success.
#[derive(Default, JsLifetime)]
pub(crate) struct Rejections<'js>(RefCell<Vec<Rejection<'js>>>);

#[derive(JsLifetime)]
struct Rejection<'js> {
    promise: JsValue<'js>,
    reason: JsValue<'js>,
}

impl<'js> Rejections<'js> {
    pub fn add(&self, promise: JsValue<'js>, reason: JsValue<'js>) {
        self.0.borrow_mut().push(Rejection { promise, reason });
    }

    /// Something started to wait for the promise after it failed.
    pub fn remove(&self, promise: &JsValue<'js>) {
        self.0
            .borrow_mut()
            .retain(|known| known.promise != *promise);
    }

    pub fn first(&self) -> Option<JsValue<'js>> {
        self.0.borrow().first().map(|first| first.reason.clone())
    }
}
