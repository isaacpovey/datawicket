use std::net::IpAddr;

use datawicket_core::{
    connection::{HostPort, SignIn, Target, Tls},
    engine::{ParsedUrl, SpecError},
};
use percent_encoding::percent_decode_str;
use secrecy::SecretString;
use tokio_postgres::config::{Config, Host};

pub(crate) const SCHEMES: &[&str] = &["postgres", "postgresql"];
pub(crate) const DEFAULT_PORT: u16 = 5432;

pub(crate) fn parse(url: &str) -> Result<ParsedUrl, SpecError> {
    let (address, query) = url.split_once('?').unwrap_or((url, ""));
    let (scheme, _) = address.split_once("://").ok_or(SpecError::UnknownUrl)?;
    if !SCHEMES.contains(&scheme) {
        return Err(SpecError::UnknownUrl);
    }
    let mut config: Config = address.parse().or(Err(SpecError::UnknownUrl))?;
    let mut ssl_mode = None;
    let mut root_certificate = None;
    let mut options = vec![];
    for pair in query.split('&').filter(|pair| !pair.is_empty()) {
        let (key, value) = parameter(pair)?;
        match key.as_str() {
            "user" => {
                config.user(value);
            }
            "password" => {
                config.password(value);
            }
            "dbname" => {
                config.dbname(value);
            }
            "sslmode" => ssl_mode = Some(value),
            "sslrootcert" => root_certificate = Some(value).filter(|path| !path.is_empty()),
            "host" | "hostaddr" | "port" => return Err(SpecError::UnknownUrl),
            // The key file's password. Options are saved as plain text.
            "sslpassword" => return Err(SpecError::EmbeddedCredentials),
            _ => options.push((key, value)),
        }
    }
    let host = single_host(&config)?;
    let password = password(&config)?;
    Ok(ParsedUrl {
        tls: tls(TlsParameters {
            ssl_mode: ssl_mode.as_deref(),
            root_certificate,
            host: &host.host,
        })?,
        target: Target {
            hosts: vec![host],
            reader: None,
            discover_hosts: false,
            user: config.get_user().map(str::to_owned),
            database: config.get_dbname().map(str::to_owned),
            options,
        },
        sign_in: match password {
            Some(_) => SignIn::Password,
            None => SignIn::None,
        },
        password,
    })
}

fn parameter(pair: &str) -> Result<(String, String), SpecError> {
    let (key, value) = pair.split_once('=').ok_or(SpecError::UnknownUrl)?;
    let decode = |text| {
        percent_decode_str(text)
            .decode_utf8()
            .map(|text| text.into_owned())
            .or(Err(SpecError::UnknownUrl))
    };
    Ok((decode(key)?, decode(value)?))
}

fn single_host(config: &Config) -> Result<HostPort, SpecError> {
    match (config.get_hosts(), config.get_ports()) {
        ([Host::Tcp(host)], []) => Ok(HostPort {
            host: host.clone(),
            port: DEFAULT_PORT,
        }),
        ([Host::Tcp(host)], [port]) => Ok(HostPort {
            host: host.clone(),
            port: *port,
        }),
        _ => Err(SpecError::UnknownUrl),
    }
}

fn password(config: &Config) -> Result<Option<SecretString>, SpecError> {
    config
        .get_password()
        .map(|password| str::from_utf8(password).map(SecretString::from))
        .transpose()
        .or(Err(SpecError::UnknownUrl))
}

struct TlsParameters<'a> {
    ssl_mode: Option<&'a str>,
    root_certificate: Option<String>,
    host: &'a str,
}

/// `prefer`, libpq's default, falls back to plain text without saying so. Only a
/// server on this machine gets that, unless the URL names a root certificate.
fn tls(parameters: TlsParameters<'_>) -> Result<Tls, SpecError> {
    let root_certificate = parameters.root_certificate.map(Into::into);
    match parameters.ssl_mode {
        Some("disable") => Ok(Tls::Off),
        None | Some("allow" | "prefer")
            if root_certificate.is_none() && is_loopback(parameters.host) =>
        {
            Ok(Tls::Off)
        }
        Some("require") if root_certificate.is_none() => Ok(Tls::Unverified),
        None | Some("allow" | "prefer" | "require" | "verify-ca" | "verify-full") => {
            Ok(Tls::Verified { root_certificate })
        }
        Some(_) => Err(SpecError::UnknownUrl),
    }
}

fn is_loopback(host: &str) -> bool {
    host == "localhost"
        || host
            .parse()
            .is_ok_and(|address: IpAddr| address.is_loopback())
}

#[cfg(test)]
mod tests {
    use secrecy::ExposeSecret;

    use super::*;

    fn verified(path: Option<&str>) -> Tls {
        Tls::Verified {
            root_certificate: path.map(Into::into),
        }
    }

    #[test]
    fn every_part_is_decoded() {
        let parsed = parse(
            "postgresql://shop%40reader:p%40ss%2Fword%3F@db.shop.example:6432/shop%20db\
             ?sslmode=verify-full&sslrootcert=/certs/shop%20ca.pem&search_path=sales%2Cpublic",
        )
        .unwrap();
        assert_eq!(
            parsed.target,
            Target {
                hosts: vec![HostPort {
                    host: "db.shop.example".to_owned(),
                    port: 6432
                }],
                reader: None,
                discover_hosts: false,
                user: Some("shop@reader".to_owned()),
                database: Some("shop db".to_owned()),
                options: vec![("search_path".to_owned(), "sales,public".to_owned())],
            }
        );
        assert_eq!(parsed.tls, verified(Some("/certs/shop ca.pem")));
        assert_eq!(parsed.sign_in, SignIn::Password);
        assert_eq!(parsed.password.unwrap().expose_secret(), "p@ss/word?");
    }

    #[test]
    fn missing_parts_take_defaults() {
        let parsed = parse("postgres://localhost").unwrap();
        assert_eq!(parsed.target.hosts[0].port, DEFAULT_PORT);
        assert_eq!(parsed.target.user, None);
        assert_eq!(parsed.target.database, None);
        assert_eq!(parsed.sign_in, SignIn::None);
        assert!(parsed.password.is_none());
    }

    #[test]
    fn a_password_in_the_query_stays_out_of_the_target() {
        let parsed = parse("postgres://db.shop.example/shop?user=me&password=s%26cret").unwrap();
        assert_eq!(parsed.target.user.as_deref(), Some("me"));
        assert_eq!(parsed.target.options, vec![]);
        assert_eq!(parsed.password.unwrap().expose_secret(), "s&cret");
    }

    #[test]
    fn ssl_modes() {
        for (host, query, expected) in [
            ("localhost", "", Tls::Off),
            ("127.0.0.1", "?sslmode=prefer", Tls::Off),
            ("[::1]", "", Tls::Off),
            (
                "localhost",
                "?sslrootcert=/ca.pem",
                verified(Some("/ca.pem")),
            ),
            (
                "localhost",
                "?sslmode=prefer&sslrootcert=/ca.pem",
                verified(Some("/ca.pem")),
            ),
            ("localhost", "?sslmode=verify-full", verified(None)),
            ("db.shop.example", "", verified(None)),
            ("db.shop.example", "?sslmode=allow", verified(None)),
            ("db.shop.example", "?sslmode=disable", Tls::Off),
            ("db.shop.example", "?sslmode=require", Tls::Unverified),
            ("db.shop.example", "?sslmode=verify-ca", verified(None)),
            (
                "db.shop.example",
                "?sslmode=require&sslrootcert=/ca.pem",
                verified(Some("/ca.pem")),
            ),
        ] {
            let parsed = parse(&format!("postgres://{host}/shop{query}")).unwrap();
            assert_eq!(parsed.tls, expected, "{host}{query}");
        }
    }

    #[test]
    fn refused_urls() {
        for (url, expected) in [
            ("mysql://localhost/shop", SpecError::UnknownUrl),
            ("host=localhost user=shop", SpecError::UnknownUrl),
            ("postgres:///shop", SpecError::UnknownUrl),
            (
                "postgres://one.example,two.example/shop",
                SpecError::UnknownUrl,
            ),
            ("postgres://%2Fvar%2Frun/shop", SpecError::UnknownUrl),
            (
                "postgres://localhost/shop?sslmode=sometimes",
                SpecError::UnknownUrl,
            ),
            (
                "postgres://localhost/shop?host=other.example",
                SpecError::UnknownUrl,
            ),
            (
                "postgres://localhost/shop?sslpassword=secret",
                SpecError::EmbeddedCredentials,
            ),
        ] {
            assert_eq!(parse(url).unwrap_err(), expected, "{url}");
        }
    }
}
