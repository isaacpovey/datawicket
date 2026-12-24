use datawicket_core::value::Value;

use crate::limits::VALUE_DEPTH_LIMIT;

/// Why a JavaScript value has no [`Value`] of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub(crate) enum Unfit {
    #[error("undefined")]
    Undefined,
    #[error("a function")]
    Function,
    #[error("a symbol")]
    Symbol,
    #[error("a Proxy")]
    Proxy,
    #[error("a promise")]
    Promise,
    #[error("a getter")]
    Getter,
    #[error("a {0}")]
    HostObject(&'static str),
    #[error("not a plain object")]
    NotPlain,
    #[error("an object with a field that would be lost")]
    LostField,
    #[error("circular")]
    Circular,
    #[error("nested more than {VALUE_DEPTH_LIMIT} levels deep")]
    TooDeep,
    #[error("text with a broken character")]
    BrokenText,
    #[error("not a valid date")]
    InvalidDate,
    #[error("too large for 64 bits")]
    IntegerTooLarge,
}

impl Unfit {
    pub fn into_shown(self) -> Value {
        let text = self.to_string();
        Value::Tagged {
            type_name: text.clone(),
            text,
        }
    }
}
