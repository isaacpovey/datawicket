use datawicket_js::{HostError, Method};

pub(super) const fn method(name: &'static str, parameters: &'static [&'static str]) -> Method {
    Method { name, parameters }
}

/// A method that mongosh has and a script here cannot use. `instead` may be empty.
pub(super) fn unsupported(method: &str, instead: &str) -> HostError {
    let message = format!("{method} is not supported. {instead}");
    HostError::Throw(message.trim_end().to_owned())
}
