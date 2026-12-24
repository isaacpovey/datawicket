use std::sync::Arc;

use datawicket_core::{
    connection::{SignIn, Target, Tls},
    engine::{Engine, SpecError},
};
use datawicket_runtime::EngineRegistry;
use secrecy::SecretString;

/// What a URL says, without its password.
#[derive(Clone)]
pub struct Spec {
    pub engine: Arc<dyn Engine>,
    pub target: Target,
    pub tls: Tls,
    pub sign_in: SignIn,
}

/// What came of reading a URL.
pub struct Address {
    /// The URL to show from now on, which has no password in it.
    pub text: String,
    pub password: Option<SecretString>,
    pub spec: Result<Spec, Unreadable>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unreadable {
    /// No engine knows the word before `://`.
    Scheme,
    Refused(SpecError),
}

/// `None` when nothing is typed.
pub fn read(text: &str, engines: &EngineRegistry) -> Option<Address> {
    let url = text.trim();
    if url.is_empty() {
        return None;
    }
    let Some(engine) = engine_for(url, engines) else {
        return Some(Address {
            text: without_password(url),
            password: None,
            spec: Err(Unreadable::Scheme),
        });
    };
    Some(match engine.parse_url(url) {
        Ok(parsed) => Address {
            text: match parsed.password {
                Some(_) => shown(url, engine.as_ref()),
                None => url.to_owned(),
            },
            password: parsed.password,
            spec: Ok(Spec {
                engine: Arc::clone(engine),
                target: parsed.target,
                tls: parsed.tls,
                sign_in: parsed.sign_in,
            }),
        },
        Err(error) => refused(url, error),
    })
}

fn engine_for<'a>(url: &str, engines: &'a EngineRegistry) -> Option<&'a Arc<dyn Engine>> {
    let (scheme, _) = url.split_once("://")?;
    engines
        .engines()
        .iter()
        .find(|engine| engine.descriptor().url_schemes.contains(&scheme))
}

/// Without the password too, which would otherwise go to the host from before.
fn refused(url: &str, error: SpecError) -> Address {
    let clean = match error {
        // Any option can hold it.
        SpecError::EmbeddedCredentials => url.split('?').next().unwrap_or_default(),
        SpecError::UnknownUrl
        | SpecError::SignIn(_)
        | SpecError::Route(_)
        | SpecError::NeedsVerifiedTls
        | SpecError::MissingRegion
        | SpecError::MissingUser
        | SpecError::ConflictingOption(_) => url,
    };
    Address {
        text: without_password(clean),
        password: None,
        spec: Err(Unreadable::Refused(error)),
    }
}

/// Nothing at all when the engine still finds a password in what is left.
fn shown(url: &str, engine: &dyn Engine) -> String {
    let text = without_password(url);
    let is_clean = engine
        .parse_url(&text)
        .is_ok_and(|parsed| parsed.password.is_none());
    if is_clean { text } else { String::new() }
}

fn without_password(url: &str) -> String {
    let Some((scheme, rest)) = url.split_once("://") else {
        return url.to_owned();
    };
    let (user, rest) = match end_of_user_info(rest) {
        Some(end) => {
            let (user_info, rest) = rest.split_at(end);
            let user = user_info.split(':').next().unwrap_or_default();
            (user, rest)
        }
        None => ("", rest),
    };
    let (address, query) = rest.split_once('?').unwrap_or((rest, ""));
    let is_password = |pair: &&str| {
        let name = pair.split('=').next().unwrap_or_default();
        name.to_ascii_lowercase().contains("password")
    };
    let kept: Vec<_> = query.split('&').filter(|pair| !is_password(pair)).collect();
    let query = match kept.join("&") {
        query if query.is_empty() => query,
        query => format!("?{query}"),
    };
    format!("{scheme}://{user}{address}{query}")
}

/// Where the `@` after the user name and password is, in the part after `://`.
fn end_of_user_info(rest: &str) -> Option<usize> {
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (authority, _) = rest.split_at(end);
    if let Some(position) = authority.rfind('@') {
        return Some(position);
    }
    // The password has a character in it that should have been encoded, unless this is a port.
    let (_, after_colon) = authority.split_once(':')?;
    let port = after_colon.split(',').next()?;
    let is_port = !port.is_empty() && port.bytes().all(|byte| byte.is_ascii_digit());
    if is_port { None } else { rest.rfind('@') }
}
