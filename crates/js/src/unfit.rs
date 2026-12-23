use datawicket_core::value::Value;
use rquickjs::{Ctx, Error, Exception};

use crate::{
    intrinsics::throw_stopped,
    limits::VALUE_DEPTH_LIMIT,
    session::Stopped,
    show::{is_identifier, shorten},
};

/// QuickJS cuts a message at 255 bytes, and the reason comes last.
const PATH_LIMIT_CHARS: usize = 50;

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

pub(crate) enum Step {
    Key(String),
    Index(usize),
}

pub(crate) enum ReadError {
    /// `path` runs from the bad value outwards.
    Unfit {
        reason: Unfit,
        path: Vec<Step>,
    },
    TooLarge,
    Stopped(Stopped),
    Script(Error),
}

impl From<Unfit> for ReadError {
    fn from(reason: Unfit) -> Self {
        Self::Unfit {
            reason,
            path: Vec::new(),
        }
    }
}

impl From<Error> for ReadError {
    fn from(error: Error) -> Self {
        Self::Script(error)
    }
}

impl ReadError {
    pub fn inside(self, step: impl FnOnce() -> Step) -> Self {
        match self {
            Self::Unfit { reason, mut path } => {
                path.push(step());
                Self::Unfit { reason, path }
            }
            other @ (Self::TooLarge | Self::Stopped(_) | Self::Script(_)) => other,
        }
    }

    pub fn throw(self, ctx: &Ctx<'_>, name: &str) -> Error {
        match self {
            Self::Unfit { reason, path } => {
                let path = path
                    .iter()
                    .rev()
                    .fold(name.to_owned(), |path, step| match step {
                        Step::Key(key) if is_identifier(key) => format!("{path}.{key}"),
                        Step::Key(key) => format!("{path}[{key:?}]"),
                        Step::Index(index) => format!("{path}[{index}]"),
                    });
                let path = shorten(&path, PATH_LIMIT_CHARS);
                Exception::throw_type(ctx, &format!("{path} is {reason}"))
            }
            Self::TooLarge => Exception::throw_range(ctx, &format!("{name} is too large")),
            Self::Stopped(stopped) => throw_stopped(ctx, stopped),
            Self::Script(error) => error,
        }
    }
}
