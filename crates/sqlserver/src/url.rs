use std::net::IpAddr;

use datawicket_core::{
    connection::{HostPort, SignIn, Target, Tls},
    engine::{ParsedUrl, SpecError},
};
use percent_encoding::percent_decode_str;
use secrecy::SecretString;
use url::Url;

pub(crate) const SCHEMES: &[&str] = &["sqlserver", "mssql"];
pub(crate) const DEFAULT_PORT: u16 = 1433;
const ENCRYPT: &str = "encrypt";
/// As in `trustStorePassword`, `AADSecurePrincipalSecret` and `keyVaultProviderClientKey`.
const SECRETS: &[&str] = &["password", "secret", "token", "providerclientkey"];

/// `sqlserver://user:password@host:1433/database?encrypt=true`, and `?database=` as Microsoft's
/// own tools write it.
pub(crate) fn parse(text: &str) -> Result<ParsedUrl, SpecError> {
    let url: Url = text.parse().or(Err(SpecError::UnknownUrl))?;
    if !SCHEMES.contains(&url.scheme()) {
        return Err(SpecError::UnknownUrl);
    }
    let host = url.host_str().filter(|host| !host.is_empty());
    let host = decoded(host.ok_or(SpecError::UnknownUrl)?)?;
    let host = host.trim_matches(['[', ']']).to_owned();
    let mut parts = Parts {
        user: some_text(url.username())?,
        password: some_text(url.password().unwrap_or_default())?,
        database: some_text(url.path().trim_start_matches('/'))?,
        ..Parts::default()
    };
    for (key, value) in url.query_pairs() {
        parts.take((&key, value.into_owned()))?;
    }
    if parts.encrypt.as_deref() == Some("strict") {
        let strict = (ENCRYPT.to_owned(), "strict".to_owned());
        parts.options.push(strict);
    }
    Ok(ParsedUrl {
        tls: tls((&parts, &host))?,
        target: Target {
            hosts: vec![HostPort {
                host,
                port: url.port().unwrap_or(DEFAULT_PORT),
            }],
            reader: None,
            discover_hosts: false,
            user: parts.user,
            database: parts.database,
            options: parts.options,
        },
        sign_in: SignIn::Password,
        password: parts.password.map(SecretString::from),
    })
}

fn decoded(text: &str) -> Result<String, SpecError> {
    let decoded = percent_decode_str(text).decode_utf8();
    Ok(decoded.or(Err(SpecError::UnknownUrl))?.into_owned())
}

fn some_text(text: &str) -> Result<Option<String>, SpecError> {
    Ok(Some(decoded(text)?).filter(|text| !text.is_empty()))
}

#[derive(Default)]
struct Parts {
    user: Option<String>,
    password: Option<String>,
    database: Option<String>,
    encrypt: Option<String>,
    trusts_any_certificate: bool,
    certificate: Option<String>,
    options: Vec<(String, String)>,
}

impl Parts {
    fn take(&mut self, (key, value): (&str, String)) -> Result<(), SpecError> {
        match key.to_ascii_lowercase().replace(' ', "").as_str() {
            "user" | "userid" | "uid" => self.user = Some(value),
            "password" | "pwd" => self.password = Some(value),
            // With both, the path names an instance.
            "database" | "databasename" if self.database.is_some() => {
                return Err(SpecError::UnknownUrl);
            }
            "database" | "databasename" => self.database = Some(value),
            "encrypt" => self.encrypt = Some(value.to_ascii_lowercase()),
            "trustservercertificate" => {
                self.trusts_any_certificate =
                    matches!(&*value.to_ascii_lowercase(), "true" | "yes");
            }
            "servercertificate" | "certificate" => {
                self.certificate = Some(value).filter(|path| !path.is_empty());
            }
            "server" | "datasource" | "port" => return Err(SpecError::UnknownUrl),
            // Those of Microsoft's other drivers. Options are saved as plain text.
            key if SECRETS.iter().any(|secret| key.contains(secret)) => {
                return Err(SpecError::EmbeddedCredentials);
            }
            _ => self.options.push((key.to_owned(), value)),
        }
        Ok(())
    }
}

pub(crate) fn option<'a>(options: &'a [(String, String)], name: &str) -> Option<&'a str> {
    let mut options = options.iter();
    let (_, value) = options.find(|(key, _)| key.replace(' ', "").eq_ignore_ascii_case(name))?;
    Some(value)
}

/// TLS before anything else is said, which SQL Server has since 2022.
pub(crate) fn is_strict(target: &Target) -> bool {
    option(&target.options, ENCRYPT).is_some_and(|value| value.eq_ignore_ascii_case("strict"))
}

/// Only a server on this machine goes without, unless the URL says so.
fn tls((parts, host): (&Parts, &str)) -> Result<Tls, SpecError> {
    let root_certificate = parts.certificate.clone().map(Into::into);
    match parts.encrypt.as_deref() {
        Some("false" | "no" | "optional" | "disable") => Ok(Tls::Off),
        // It means nothing together with these.
        Some("strict") => Ok(Tls::Verified { root_certificate }),
        None | Some("true" | "yes" | "mandatory") if parts.trusts_any_certificate => {
            Ok(Tls::Unverified)
        }
        None if root_certificate.is_none() && is_loopback(host) => Ok(Tls::Off),
        None | Some("true" | "yes" | "mandatory") => Ok(Tls::Verified { root_certificate }),
        Some(_) => Err(SpecError::UnknownUrl),
    }
}

fn is_loopback(host: &str) -> bool {
    let address = host.parse();
    host == "localhost" || address.is_ok_and(|address: IpAddr| address.is_loopback())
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
            "sqlserver://shop%40reader:p%40ss%2Fword%3F@db.shop.example:14330/shop%20db\
             ?encrypt=true&ApplicationIntent=ReadOnly",
        )
        .unwrap();
        assert_eq!(
            parsed.target,
            Target {
                hosts: vec![HostPort {
                    host: "db.shop.example".to_owned(),
                    port: 14330
                }],
                reader: None,
                discover_hosts: false,
                user: Some("shop@reader".to_owned()),
                database: Some("shop db".to_owned()),
                options: vec![("ApplicationIntent".to_owned(), "ReadOnly".to_owned())],
            }
        );
        assert_eq!(parsed.tls, verified(None));
        assert_eq!(parsed.password.unwrap().expose_secret(), "p@ss/word?");
    }

    #[test]
    fn missing_parts_take_defaults() {
        let parsed = parse("mssql://localhost").unwrap();
        assert_eq!(parsed.target.hosts[0].port, DEFAULT_PORT);
        assert_eq!(parsed.target.user, None);
        assert_eq!(parsed.target.database, None);
        assert!(parsed.password.is_none());
    }

    #[test]
    fn microsoft_puts_the_database_in_the_query() {
        let parsed = parse("sqlserver://me@db.shop.example?database=shop").unwrap();
        assert_eq!(parsed.target.database.as_deref(), Some("shop"));
        assert_eq!(parsed.target.options, vec![]);
    }

    #[test]
    fn encryption() {
        for (host, query, expected) in [
            ("localhost", "", Tls::Off),
            ("127.0.0.1", "", Tls::Off),
            ("[::1]", "", Tls::Off),
            ("localhost", "?encrypt=true", verified(None)),
            ("localhost", "?TrustServerCertificate=true", Tls::Unverified),
            ("db.shop.example", "", verified(None)),
            ("db.shop.example", "?encrypt=false", Tls::Off),
            ("db.shop.example", "?encrypt=strict", verified(None)),
            (
                "db.shop.example",
                "?encrypt=strict&trustServerCertificate=true",
                verified(None),
            ),
            (
                "db.shop.example",
                "?encrypt=true&trustServerCertificate=true",
                Tls::Unverified,
            ),
            (
                "db.shop.example",
                "?serverCertificate=/a.pem",
                verified(Some("/a.pem")),
            ),
        ] {
            let parsed = parse(&format!("sqlserver://{host}/shop{query}")).unwrap();
            assert_eq!(parsed.tls, expected, "{host}{query}");
        }
    }

    #[test]
    fn the_last_word_on_encryption_counts() {
        for (query, expected) in [
            ("encrypt=strict", true),
            ("encrypt=true&encrypt=strict", true),
            ("encrypt=strict&encrypt=true", false),
        ] {
            let parsed = parse(&format!("sqlserver://db.shop.example/shop?{query}")).unwrap();
            assert_eq!(is_strict(&parsed.target), expected, "{query}");
        }
    }

    #[test]
    fn secrets_are_not_saved_as_options() {
        for option in [
            "accessToken",
            "trustStorePassword",
            "client Key Password",
            "AADSecurePrincipalSecret",
            "keyVaultProviderClientKey",
        ] {
            let url = format!("sqlserver://localhost/shop?{option}=a");
            let refused = parse(&url).unwrap_err();
            assert_eq!(refused, SpecError::EmbeddedCredentials, "{option}");
        }
    }

    #[test]
    fn refused_urls() {
        for (url, expected) in [
            ("postgres://localhost/shop", SpecError::UnknownUrl),
            ("Server=localhost;Database=shop", SpecError::UnknownUrl),
            ("sqlserver:///shop", SpecError::UnknownUrl),
            (
                "sqlserver://localhost/instance?database=shop",
                SpecError::UnknownUrl,
            ),
            (
                "sqlserver://localhost/shop?encrypt=sometimes",
                SpecError::UnknownUrl,
            ),
            (
                "sqlserver://localhost/shop?server=other",
                SpecError::UnknownUrl,
            ),
        ] {
            assert_eq!(parse(url).unwrap_err(), expected, "{url}");
        }
    }
}
