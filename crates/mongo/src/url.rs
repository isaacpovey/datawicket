use datawicket_core::{
    connection::{HostPort, SignIn, Target, Tls},
    engine::{ParsedUrl, SpecError},
};
use mongodb::options::{AuthMechanism, ConnectionString, Credential, HostInfo, ServerAddress};
use percent_encoding::percent_decode_str;
use secrecy::SecretString;

pub(crate) const SCHEMES: &[&str] = &["mongodb", "mongodb+srv"];
pub(crate) const DEFAULT_PORT: u16 = 27017;

pub(crate) const AUTH_MECHANISM: &str = "authMechanism";
/// Holds the session token of AWS keys, and options are saved as plain text.
const MECHANISM_PROPERTIES: &str = "authMechanismProperties";
/// These live in `Connection::tls` and nowhere else, so that the two cannot disagree.
const TLS_OPTIONS: [&str; 6] = [
    "tls",
    "ssl",
    "tlsInsecure",
    "tlsAllowInvalidCertificates",
    "tlsAllowInvalidHostnames",
    "tlsCAFile",
];

/// What AWS tools use when nobody names a profile. A URL has no place for one.
const DEFAULT_PROFILE: &str = "default";

pub(crate) fn parse(url: &str) -> Result<ParsedUrl, SpecError> {
    let (address, query) = url.split_once('?').unwrap_or((url, ""));
    let options = options(query)?;
    if options.iter().any(is_secret) {
        return Err(SpecError::EmbeddedCredentials);
    }
    let parsed = ConnectionString::parse(url).or(Err(SpecError::UnknownUrl))?;
    let credential = parsed.credential.unwrap_or_default();
    let sign_in = sign_in(&credential);
    let is_aws = matches!(sign_in, SignIn::AwsIam { .. });
    // The driver drops a password without a user name, so look for any sign of either.
    if is_aws && address.contains('@') {
        return Err(SpecError::EmbeddedCredentials);
    }
    Ok(ParsedUrl {
        target: Target {
            reader: None,
            discover_hosts: matches!(parsed.host_info, HostInfo::DnsRecord(_)),
            hosts: hosts(parsed.host_info)?,
            user: credential.username,
            database: parsed.default_database,
            options: options
                .into_iter()
                .filter(|option| !is_tls(option) && !(is_aws && is_named(option, AUTH_MECHANISM)))
                .collect(),
        },
        tls: tls(parsed.tls),
        sign_in,
        password: credential.password.map(SecretString::from),
    })
}

/// The driver replaces bytes that are not UTF-8, so the options are decoded here.
fn options(query: &str) -> Result<Vec<(String, String)>, SpecError> {
    query
        .split('&')
        .filter(|pair| !pair.is_empty())
        .map(|pair| {
            let (name, value) = pair.split_once('=').ok_or(SpecError::UnknownUrl)?;
            let value = percent_decode_str(value)
                .decode_utf8()
                .or(Err(SpecError::UnknownUrl))?;
            Ok((name.to_owned(), value.into_owned()))
        })
        .collect()
}

pub(crate) fn is_named((name, _): &(String, String), expected: &str) -> bool {
    name.eq_ignore_ascii_case(expected)
}

pub(crate) fn is_tls(option: &(String, String)) -> bool {
    TLS_OPTIONS.iter().any(|name| is_named(option, name))
}

pub(crate) fn is_secret(option: &(String, String)) -> bool {
    is_named(option, MECHANISM_PROPERTIES)
}

fn hosts(host_info: HostInfo) -> Result<Vec<HostPort>, SpecError> {
    match host_info {
        HostInfo::DnsRecord(host) => Ok(vec![HostPort {
            host,
            port: DEFAULT_PORT,
        }]),
        HostInfo::HostIdentifiers(addresses) => addresses.into_iter().map(host_port).collect(),
        _ => Err(SpecError::UnknownUrl),
    }
}

fn host_port(address: ServerAddress) -> Result<HostPort, SpecError> {
    let ServerAddress::Tcp { host, port } = address else {
        return Err(SpecError::UnknownUrl);
    };
    Ok(HostPort {
        host,
        port: port.unwrap_or(DEFAULT_PORT),
    })
}

fn sign_in(credential: &Credential) -> SignIn {
    match (&credential.mechanism, &credential.username) {
        (Some(AuthMechanism::MongoDbAws), _) => SignIn::AwsIam {
            profile: DEFAULT_PROFILE.to_owned(),
            region: None,
        },
        // The certificate file signs in, and holds the user name
        (Some(AuthMechanism::MongoDbX509), _) | (_, None) => SignIn::None,
        (_, Some(_)) => SignIn::Password,
    }
}

fn tls(parsed: Option<mongodb::options::Tls>) -> Tls {
    match parsed {
        None | Some(mongodb::options::Tls::Disabled) => Tls::Off,
        Some(mongodb::options::Tls::Enabled(options)) => match options.allow_invalid_certificates {
            Some(true) => Tls::Unverified,
            None | Some(false) => Tls::Verified {
                root_certificate: options.ca_file_path,
            },
        },
    }
}
