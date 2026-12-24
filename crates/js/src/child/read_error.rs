use rquickjs::{Ctx, Error, Exception};

use crate::{
    show::{is_identifier, shorten},
    unfit::Unfit,
};

/// QuickJS cuts a message at 255 bytes, and the reason comes last.
const PATH_LIMIT_CHARS: usize = 50;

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
            other @ (Self::TooLarge | Self::Script(_)) => other,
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
            Self::Script(error) => error,
        }
    }
}
