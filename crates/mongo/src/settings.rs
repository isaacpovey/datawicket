use datawicket_core::{
    connection::{Connection, HostPort, Route, RouteKind, SignIn, SignInKind, Target, Tls},
    engine::SpecError,
};
use mongodb::options::{
    AuthMechanism, ConnectionString, Credential, HostInfo, ServerAddress, TlsOptions,
};
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};

use crate::url::{AUTH_MECHANISM, is_named, is_secret, is_tls};

const POOL_SIZE: u32 = 6;
const AWS_MECHANISM: &str = "MONGODB-AWS";
const AUTH_SOURCE: &str = "authSource";
const AWS_SOURCE: &str = "$external";

/// Everything the driver needs except the secrets and the address to dial. The saved options go
/// through the driver's own parser, and what the app decides then replaces what they say.
pub(crate) fn settings(connection: &Connection) -> Result<ConnectionString, SpecError> {
    let target = &connection.target;
    check_route(connection)?;
    let mut settings = parse_options(connection)?;
    settings.host_info = host_info(target)?;
    settings.credential = credential(connection, settings.credential)?;
    settings.tls = Some(tls(&connection.tls, settings.tls));
    settings.default_database = target.database.clone();
    settings.max_pool_size = Some(POOL_SIZE);
    settings.min_pool_size = None;
    // Whoever approved a write approved it once
    settings.retry_writes = Some(false);
    if let Route::Ssh { .. } = connection.route {
        settings.direct_connection = Some(true);
    }
    Ok(settings)
}

/// The driver checks a certificate against the address it dials, which through a tunnel is this
/// machine. It also dials every member it hears of, and a tunnel leads to one.
fn check_route(connection: &Connection) -> Result<(), SpecError> {
    let target = &connection.target;
    match &connection.route {
        Route::Direct => Ok(()),
        Route::Ssh { .. } => match (target.hosts.len(), target.discover_hosts, &connection.tls) {
            (1, false, Tls::Off) => Ok(()),
            _ => Err(SpecError::Route(RouteKind::Ssh)),
        },
        Route::AwsSsm { .. } => Err(SpecError::Route(RouteKind::AwsSsm)),
    }
}

fn parse_options(connection: &Connection) -> Result<ConnectionString, SpecError> {
    let options = &connection.target.options;
    if options.iter().any(is_secret) {
        return Err(SpecError::EmbeddedCredentials);
    }
    let conflicts = |option: &&_| conflicts(option, &connection.sign_in);
    if let Some((name, _)) = options.iter().find(conflicts) {
        return Err(SpecError::ConflictingOption(name.clone()));
    }
    let scheme = match connection.target.discover_hosts {
        true => "mongodb+srv",
        false => "mongodb",
    };
    // Some mechanisms are refused without a user and password. The real ones come later.
    let (user, mechanism) = match connection.sign_in {
        SignIn::None => ("", None),
        SignIn::Password => ("user:password@", None),
        SignIn::AwsIam { .. } => ("", Some((AUTH_MECHANISM, AWS_MECHANISM))),
    };
    let query: Vec<_> = options
        .iter()
        .map(|(name, value)| (name.as_str(), value.as_str()))
        .chain(mechanism)
        .map(|(name, value)| {
            let name = utf8_percent_encode(name, NON_ALPHANUMERIC);
            format!("{name}={}", utf8_percent_encode(value, NON_ALPHANUMERIC))
        })
        .collect();
    ConnectionString::parse(format!("{scheme}://{user}localhost/?{}", query.join("&")))
        .or(Err(SpecError::UnknownUrl))
}

/// Whether the connection itself already says what this option is about.
fn conflicts(option: &(String, String), sign_in: &SignIn) -> bool {
    let conflicts_with_aws = is_named(option, AUTH_MECHANISM)
        || (is_named(option, AUTH_SOURCE) && option.1 != AWS_SOURCE);
    match sign_in {
        SignIn::AwsIam { .. } => is_tls(option) || conflicts_with_aws,
        SignIn::None | SignIn::Password => is_tls(option),
    }
}

fn host_info(target: &Target) -> Result<HostInfo, SpecError> {
    if target
        .hosts
        .iter()
        .any(|address| address.host.is_empty() || address.port == 0)
    {
        return Err(SpecError::UnknownUrl);
    }
    match (target.discover_hosts, target.hosts.as_slice()) {
        (_, []) | (true, [_, _, ..]) => Err(SpecError::UnknownUrl),
        (true, [address]) => Ok(HostInfo::DnsRecord(address.host.clone())),
        (false, addresses) => Ok(HostInfo::HostIdentifiers(
            addresses.iter().map(server_address).collect(),
        )),
    }
}

fn server_address(address: &HostPort) -> ServerAddress {
    ServerAddress::Tcp {
        host: address.host.clone(),
        port: Some(address.port),
    }
}

/// Without the password or keys, which are asked for when connecting.
fn credential(
    connection: &Connection,
    parsed: Option<Credential>,
) -> Result<Option<Credential>, SpecError> {
    let mechanism = parsed.as_ref().and_then(|found| found.mechanism.clone());
    let user = connection.target.user.clone();
    let user = user.filter(|user| !user.is_empty());
    match (&connection.sign_in, parsed) {
        (SignIn::AwsIam { .. }, _) if user.is_some() => Err(SpecError::EmbeddedCredentials),
        (SignIn::AwsIam { .. }, Some(parsed)) => aws_credential(&connection.tls, parsed).map(Some),
        // Left alone, the driver would sign in with whatever AWS keys it finds on this machine
        (SignIn::None | SignIn::Password, _) if mechanism == Some(AuthMechanism::MongoDbAws) => {
            Err(SpecError::SignIn(SignInKind::AwsIam))
        }
        (SignIn::Password, _) if user.is_none() => Err(SpecError::MissingUser),
        (SignIn::Password, Some(parsed)) => Ok(Some(of_user(user, parsed))),
        (SignIn::AwsIam { .. }, None) => Err(SpecError::SignIn(SignInKind::AwsIam)),
        (SignIn::Password, None) => Err(SpecError::SignIn(SignInKind::Password)),
        // The server compares this name with the certificate's
        (SignIn::None, Some(parsed)) if mechanism == Some(AuthMechanism::MongoDbX509) => {
            Ok(Some(of_user(user, parsed)))
        }
        (SignIn::None, parsed) => Ok(parsed),
    }
}

fn of_user(user: Option<String>, parsed: Credential) -> Credential {
    let mut credential = parsed;
    credential.username = user;
    credential.password = None;
    credential
}

fn aws_credential(tls: &Tls, parsed: Credential) -> Result<Credential, SpecError> {
    if !matches!(tls, Tls::Verified { .. }) {
        return Err(SpecError::NeedsVerifiedTls);
    }
    let mut credential = parsed;
    // An SRV lookup may name a source, and it counts wherever none is set
    credential.source = Some(AWS_SOURCE.to_owned());
    Ok(credential)
}

fn tls(wanted: &Tls, parsed: Option<mongodb::options::Tls>) -> mongodb::options::Tls {
    let mut options = match parsed {
        Some(mongodb::options::Tls::Enabled(options)) => options,
        None | Some(mongodb::options::Tls::Disabled) => TlsOptions::default(),
    };
    match wanted {
        Tls::Off => return mongodb::options::Tls::Disabled,
        Tls::Unverified => options.allow_invalid_certificates = Some(true),
        Tls::Verified { root_certificate } => options.ca_file_path.clone_from(root_certificate),
    }
    mongodb::options::Tls::Enabled(options)
}

#[cfg(test)]
mod tests {
    use datawicket_core::connection::{ConnectionId, EngineId, Environment};
    use mongodb::options::ReadPreference;

    use super::*;
    use crate::url;

    fn connection(options: &[(&str, &str)]) -> Connection {
        Connection {
            id: ConnectionId::generate(),
            folder: None,
            position: 0,
            name: "activity".to_owned(),
            engine: EngineId("mongo".to_owned()),
            environment: Environment::Development,
            read_only: false,
            target: Target {
                hosts: vec![HostPort {
                    host: "db.activity.example".to_owned(),
                    port: 27017,
                }],
                reader: None,
                discover_hosts: false,
                user: None,
                database: None,
                options: options
                    .iter()
                    .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
                    .collect(),
            },
            sign_in: SignIn::None,
            route: Route::Direct,
            tls: Tls::Off,
        }
    }

    #[test]
    fn iam_names_its_source_before_the_lookup() {
        let mut connection = connection(&[]);
        connection.target.discover_hosts = true;
        connection.sign_in = SignIn::AwsIam {
            profile: "activity".to_owned(),
            region: None,
        };
        connection.tls = Tls::Verified {
            root_certificate: None,
        };
        let settings = settings(&connection).unwrap();
        assert!(matches!(settings.host_info, HostInfo::DnsRecord(_)));
        let credential = settings.credential.unwrap();
        assert_eq!(credential.mechanism, Some(AuthMechanism::MongoDbAws));
        assert_eq!(credential.source.as_deref(), Some("$external"));
    }

    #[test]
    fn what_the_app_decides_beats_the_options() {
        let settings = settings(&connection(&[
            ("maxPoolSize", "50"),
            ("minPoolSize", "10"),
            ("retryWrites", "true"),
            ("readPreference", "secondaryPreferred"),
        ]))
        .unwrap();
        assert_eq!(settings.max_pool_size, Some(6));
        assert_eq!(settings.min_pool_size, None);
        assert_eq!(settings.retry_writes, Some(false));
        assert_eq!(settings.direct_connection, None);
        assert!(matches!(
            settings.read_preference,
            Some(ReadPreference::SecondaryPreferred { .. })
        ));
    }

    #[test]
    fn a_tunnel_leads_to_one_server() {
        let mut connection = connection(&[("directConnection", "false")]);
        connection.route = Route::Ssh {
            host: "bastion.activity.example".to_owned(),
            port: 22,
            user: "activity".to_owned(),
            key: None,
        };
        let settings = settings(&connection).unwrap();
        assert_eq!(settings.direct_connection, Some(true));
    }

    #[test]
    fn a_certificate_signs_in_as_the_user_in_the_url() {
        for (address, user) in [
            ("CN%3Dreader@db.example", Some("CN=reader")),
            ("db.example", None),
        ] {
            let url = format!("mongodb://{address}/?authMechanism=MONGODB-X509&tls=true");
            let parsed = url::parse(&url).unwrap();
            let credential = settings(&Connection {
                target: parsed.target,
                sign_in: parsed.sign_in,
                tls: parsed.tls,
                ..connection(&[])
            })
            .unwrap()
            .credential
            .unwrap();
            assert_eq!(credential.mechanism, Some(AuthMechanism::MongoDbX509));
            assert_eq!(credential.username.as_deref(), user);
        }
    }

    #[test]
    fn a_sign_in_without_a_credential_is_refused() {
        let refusal = |sign_in, user: Option<&str>| {
            let mut connection = connection(&[]);
            connection.sign_in = sign_in;
            connection.target.user = user.map(str::to_owned);
            credential(&connection, None).unwrap_err()
        };
        let iam = SignIn::AwsIam {
            profile: "activity".to_owned(),
            region: None,
        };
        assert_eq!(refusal(iam, None), SpecError::SignIn(SignInKind::AwsIam));
        assert_eq!(
            refusal(SignIn::Password, Some("reader")),
            SpecError::SignIn(SignInKind::Password)
        );
    }

    #[test]
    fn tls_is_what_the_connection_says() {
        let options = |options| match settings(&options).unwrap().tls {
            Some(mongodb::options::Tls::Enabled(options)) => Some(options),
            Some(mongodb::options::Tls::Disabled) | None => None,
        };
        let with = |tls| Connection {
            tls,
            ..connection(&[("tlsCertificateKeyFile", "/certs/me.pem")])
        };
        let verified = options(with(Tls::Verified {
            root_certificate: Some("/certs/ca.pem".into()),
        }))
        .unwrap();
        assert_ne!(verified.allow_invalid_certificates, Some(true));
        assert_eq!(verified.ca_file_path, Some("/certs/ca.pem".into()));
        assert_eq!(verified.cert_key_file_path, Some("/certs/me.pem".into()));
        let unverified = options(with(Tls::Unverified)).unwrap();
        assert_eq!(unverified.allow_invalid_certificates, Some(true));
        assert!(options(with(Tls::Off)).is_none());
    }
}
