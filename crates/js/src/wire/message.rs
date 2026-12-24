use std::ops::Range;

use datawicket_core::value::Value;

use super::{Broken, Decoder, Encoder, Message};
use crate::host::{HostClass, Method};

/// Stands for a host object, which stays in the app.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct Handle(pub u64);

#[derive(Debug, PartialEq)]
pub(crate) enum FromChild {
    /// Comes first. The number is [`crate::limits::BUILD`] of the program that says it. This
    /// message must never change, or another version is not told from a broken program.
    Hello {
        build: u64,
        sandbox: Sandbox,
    },
    /// Waits for a [`ToChild::Answer`].
    Call {
        object: Handle,
        question: Question,
    },
    /// The script let go of the object.
    Release(Handle),
    Print(String),
    /// A label is the place in the source that the app takes it from.
    Result {
        label: Range<usize>,
        value: Value,
    },
    /// Asks the app to show what the object stands for. Waits for a [`ToChild::Answer`].
    HostResult {
        label: Range<usize>,
        object: Handle,
    },
    /// Comes last.
    Finished(Result<(), Failure>),
}

/// The one that macOS puts a program in because of its signature.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Sandbox {
    On,
    Off,
}

#[derive(Debug, PartialEq)]
pub(crate) struct Question {
    pub asked: Asked,
    pub arguments: Vec<Value>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Asked {
    /// The place of the method in its class.
    Method(usize),
    Member,
    NextItem,
}

/// The ways a script can fail that its own program can tell. Cancel, time and refusals are
/// for the app to say.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Failure {
    Thrown {
        message: String,
        /// In bytes from the start of the source.
        offset: Option<usize>,
    },
    NeverSettles,
    OutOfMemory,
    TooMuchOutput,
    EngineFailed,
}

/// The child trusts these: its limits for them are those of its own memory.
#[derive(Debug, PartialEq)]
pub(crate) enum ToChild {
    Start {
        source: String,
        globals: Vec<SentGlobal>,
    },
    /// The error is one that the script may catch.
    Answer(Result<SentReply, String>),
}

#[derive(Debug, PartialEq)]
pub(crate) enum SentGlobal {
    Object {
        name: &'static str,
        object: SentObject,
    },
    Functions(SentObject),
}

#[derive(Debug, PartialEq)]
pub(crate) enum SentReply {
    Value(Value),
    Object(SentObject),
    Undefined,
}

#[derive(Debug, PartialEq)]
pub(crate) struct SentObject {
    pub handle: Handle,
    /// Classes are counted from 0 in the order they are first sent.
    pub class: usize,
    /// Comes with the first object of its class.
    pub definition: Option<&'static HostClass>,
}

impl Message for FromChild {
    fn encode(&self, to: &mut Encoder) {
        match self {
            Self::Hello { build, sandbox } => {
                to.byte(0);
                to.raw(&build.to_le_bytes());
                to.byte(u8::from(*sandbox == Sandbox::On));
            }
            Self::Call { object, question } => {
                to.byte(1);
                to.handle(*object);
                to.asked(question.asked);
                to.list(&question.arguments, Encoder::value);
            }
            Self::Release(handle) => {
                to.byte(2);
                to.handle(*handle);
            }
            Self::Print(text) => {
                to.byte(3);
                to.text(text);
            }
            Self::Result { label, value } => {
                to.byte(4);
                to.range(label);
                to.value(value);
            }
            Self::HostResult { label, object } => {
                to.byte(5);
                to.range(label);
                to.handle(*object);
            }
            Self::Finished(outcome) => {
                to.byte(6);
                to.option(outcome.as_ref().err(), Encoder::failure);
            }
        }
    }

    fn decode(from: &mut Decoder<'_>) -> Result<Self, Broken> {
        Ok(match from.byte()? {
            0 => Self::Hello {
                build: u64::from_le_bytes(from.raw()?),
                sandbox: if from.flag()? {
                    Sandbox::On
                } else {
                    Sandbox::Off
                },
            },
            1 => Self::Call {
                object: from.handle()?,
                question: Question {
                    asked: from.asked()?,
                    arguments: from.list(Decoder::value)?,
                },
            },
            2 => Self::Release(from.handle()?),
            3 => Self::Print(from.text()?),
            4 => Self::Result {
                label: from.range()?,
                value: from.value()?,
            },
            5 => Self::HostResult {
                label: from.range()?,
                object: from.handle()?,
            },
            6 => Self::Finished(from.option(Decoder::failure)?.map_or(Ok(()), Err)),
            _ => return Err(Broken),
        })
    }
}

impl Message for ToChild {
    fn encode(&self, to: &mut Encoder) {
        match self {
            Self::Start { source, globals } => {
                to.byte(0);
                to.text(source);
                to.list(globals, |to, global| match global {
                    SentGlobal::Object { name, object } => {
                        to.option(Some(name), |to, name| to.text(name));
                        to.object(object);
                    }
                    SentGlobal::Functions(object) => {
                        to.option(None::<&str>, Encoder::text);
                        to.object(object);
                    }
                });
            }
            Self::Answer(Ok(SentReply::Value(value))) => {
                to.byte(1);
                to.value(value);
            }
            Self::Answer(Ok(SentReply::Object(object))) => {
                to.byte(2);
                to.object(object);
            }
            Self::Answer(Ok(SentReply::Undefined)) => to.byte(3),
            Self::Answer(Err(message)) => {
                to.byte(4);
                to.text(message);
            }
        }
    }

    fn decode(from: &mut Decoder<'_>) -> Result<Self, Broken> {
        Ok(match from.byte()? {
            0 => Self::Start {
                source: from.text()?,
                globals: from.list(|from| {
                    Ok(match from.option(Decoder::name)? {
                        Some(name) => SentGlobal::Object {
                            name,
                            object: from.object()?,
                        },
                        None => SentGlobal::Functions(from.object()?),
                    })
                })?,
            },
            1 => Self::Answer(Ok(SentReply::Value(from.value()?))),
            2 => Self::Answer(Ok(SentReply::Object(from.object()?))),
            3 => Self::Answer(Ok(SentReply::Undefined)),
            4 => Self::Answer(Err(from.text()?)),
            _ => return Err(Broken),
        })
    }
}

impl Encoder {
    fn handle(&mut self, Handle(number): Handle) {
        self.raw(&number.to_le_bytes());
    }

    fn range(&mut self, range: &Range<usize>) {
        self.length(range.start);
        self.length(range.end);
    }

    fn asked(&mut self, asked: Asked) {
        match asked {
            Asked::Method(index) => {
                self.byte(0);
                self.length(index);
            }
            Asked::Member => self.byte(1),
            Asked::NextItem => self.byte(2),
        }
    }

    fn failure(&mut self, failure: &Failure) {
        match failure {
            Failure::Thrown { message, offset } => {
                self.byte(0);
                self.text(message);
                self.option(*offset, Self::length);
            }
            Failure::NeverSettles => self.byte(1),
            Failure::OutOfMemory => self.byte(2),
            Failure::TooMuchOutput => self.byte(3),
            Failure::EngineFailed => self.byte(4),
        }
    }

    fn object(&mut self, object: &SentObject) {
        self.handle(object.handle);
        self.length(object.class);
        self.option(object.definition, |to, class| {
            to.text(class.name);
            to.list(class.methods, |to, method| {
                to.text(method.name);
                to.list(method.parameters, |to, name| to.text(name));
            });
            for name in [class.member, class.next_item, class.result] {
                to.option(name, Self::text);
            }
        });
    }
}

impl Decoder<'_> {
    fn handle(&mut self) -> Result<Handle, Broken> {
        self.raw().map(u64::from_le_bytes).map(Handle)
    }

    fn range(&mut self) -> Result<Range<usize>, Broken> {
        Ok(self.length()?..self.length()?)
    }

    fn asked(&mut self) -> Result<Asked, Broken> {
        Ok(match self.byte()? {
            0 => Asked::Method(self.length()?),
            1 => Asked::Member,
            2 => Asked::NextItem,
            _ => return Err(Broken),
        })
    }

    fn failure(&mut self) -> Result<Failure, Broken> {
        Ok(match self.byte()? {
            0 => Failure::Thrown {
                message: self.text()?,
                offset: self.option(Self::length)?,
            },
            1 => Failure::NeverSettles,
            2 => Failure::OutOfMemory,
            3 => Failure::TooMuchOutput,
            4 => Failure::EngineFailed,
            _ => return Err(Broken),
        })
    }

    /// Kept for good, like the names in the app. Only for the child, which gets a few classes
    /// and ends with its script.
    fn name(&mut self) -> Result<&'static str, Broken> {
        self.text().map(|name| &*name.leak())
    }

    fn object(&mut self) -> Result<SentObject, Broken> {
        Ok(SentObject {
            handle: self.handle()?,
            class: self.length()?,
            definition: self.option(|from| {
                let class = HostClass {
                    name: from.name()?,
                    methods: from.list(Self::method)?.leak(),
                    member: from.option(Self::name)?,
                    next_item: from.option(Self::name)?,
                    result: from.option(Self::name)?,
                };
                Ok(&*Box::leak(Box::new(class)))
            })?,
        })
    }

    fn method(&mut self) -> Result<Method, Broken> {
        Ok(Method {
            name: self.name()?,
            parameters: self.list(Self::name)?.leak(),
        })
    }
}
