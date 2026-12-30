use std::{
    num::NonZeroU16,
    path::{Path, PathBuf},
    sync::Arc,
};

use datawicket_aws::region_of;
use datawicket_core::{
    connection::{
        Connection, ConnectionId, Environment, FolderId, HostPort, Route, RouteKind, SignIn,
        SignInKind, Target, Tls,
    },
    engine::{Engine, IamRegion},
};

use super::{
    address::Spec,
    routing::{ReadFrom, ReaderUnavailable},
};
use crate::console::Access;

/// A connection as far as it is filled in.
#[derive(Clone)]
pub struct Draft {
    pub origin: Origin,
    pub picked: Picked,
    pub texts: Texts<String>,
}

/// What the form does not change.
#[derive(Clone)]
pub struct Origin {
    pub id: ConnectionId,
    pub position: i64,
    /// `None` for a new connection.
    pub saved: Option<Arc<Connection>>,
    /// What `~` stands for.
    pub home: PathBuf,
}

/// Everything that is not typed.
#[derive(Clone)]
pub struct Picked {
    pub engine: Arc<dyn Engine>,
    /// Follows the user name until somebody picks one.
    pub sign_in: Option<SignInKind>,
    pub route: RouteKind,
    pub tls: TlsKind,
    /// Follows the host and name until somebody picks one.
    pub environment: Option<Environment>,
    pub access: Access,
    pub folder: Option<FolderId>,
    pub profile: Option<String>,
    /// The profile for the tunnel, when it is not the one that signs in.
    pub tunnel_profile: Option<String>,
    /// The tunnel ends in another region than the one that signs in. The form shows this for a
    /// connection that was saved that way, and does not offer it otherwise.
    pub has_tunnel_region: bool,
    pub(super) read_from: ReadFrom,
    pub(super) fallback: ReaderUnavailable,
    pub discover_hosts: bool,
    pub options: Vec<(String, String)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TlsKind {
    Off,
    Unverified,
    Verified,
}

/// One of each thing that is typed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Texts<T> {
    pub name: T,
    /// Several have commas between them.
    pub hosts: T,
    pub reader: T,
    pub user: T,
    pub database: T,
    pub root_certificate: T,
    pub region: T,
    /// Empty when it is the same one.
    pub tunnel_region: T,
    pub instance: T,
    pub ssh_host: T,
    pub ssh_user: T,
    pub ssh_key: T,
}

impl<T> Texts<T> {
    pub fn map<U>(&self, mut read: impl FnMut(&T) -> U) -> Texts<U> {
        Texts {
            name: read(&self.name),
            hosts: read(&self.hosts),
            reader: read(&self.reader),
            user: read(&self.user),
            database: read(&self.database),
            root_certificate: read(&self.root_certificate),
            region: read(&self.region),
            tunnel_region: read(&self.tunnel_region),
            instance: read(&self.instance),
            ssh_host: read(&self.ssh_host),
            ssh_user: read(&self.ssh_user),
            ssh_key: read(&self.ssh_key),
        }
    }

    pub fn iter(&self) -> impl Iterator<Item = &T> {
        [
            &self.name,
            &self.hosts,
            &self.reader,
            &self.user,
            &self.database,
            &self.root_certificate,
            &self.region,
            &self.tunnel_region,
            &self.instance,
            &self.ssh_host,
            &self.ssh_user,
            &self.ssh_key,
        ]
        .into_iter()
    }
}

impl From<&Tls> for TlsKind {
    fn from(tls: &Tls) -> Self {
        match tls {
            Tls::Off => Self::Off,
            Tls::Unverified => Self::Unverified,
            Tls::Verified { .. } => Self::Verified,
        }
    }
}

impl Draft {
    pub fn new((origin, folder): (Origin, Option<FolderId>), engine: Arc<dyn Engine>) -> Self {
        Self {
            origin,
            picked: Picked {
                engine,
                sign_in: None,
                route: RouteKind::Direct,
                tls: TlsKind::Verified,
                environment: None,
                access: Access::Writable,
                folder,
                profile: None,
                tunnel_profile: None,
                has_tunnel_region: false,
                read_from: ReadFrom::Writer,
                fallback: ReaderUnavailable::Fail,
                discover_hosts: false,
                options: vec![],
            },
            texts: Texts::default(),
        }
    }

    pub fn of((saved, engine): (&Connection, Arc<dyn Engine>), home: PathBuf) -> Self {
        let iam_profile = match &saved.sign_in {
            SignIn::None | SignIn::Password => None,
            SignIn::AwsIam { profile, .. } => Some(profile.clone()),
        };
        let texts = Texts {
            name: saved.name.clone(),
            ..target_texts(&saved.target, &saved.tls)
        };
        let (texts, tunnel_profile) = with_route(texts, &saved.route);
        let texts = with_regions(texts, saved);
        Self {
            origin: Origin {
                id: saved.id,
                position: saved.position,
                saved: Some(Arc::new(saved.clone())),
                home,
            },
            picked: Picked {
                engine,
                sign_in: Some(saved.sign_in.kind()),
                route: saved.route.kind(),
                tls: (&saved.tls).into(),
                environment: Some(saved.environment),
                access: if saved.read_only {
                    Access::ReadOnly
                } else {
                    Access::Writable
                },
                folder: saved.folder,
                profile: iam_profile.clone().or_else(|| tunnel_profile.clone()),
                tunnel_profile: tunnel_profile.filter(|it| Some(it) != iam_profile.as_ref()),
                has_tunnel_region: !texts.tunnel_region.is_empty(),
                read_from: ReadFrom::of(&saved.target),
                fallback: match &saved.target.reader {
                    Some(reader) if reader.fallback => ReaderUnavailable::UseWriter,
                    _ => ReaderUnavailable::Fail,
                },
                discover_hosts: saved.target.discover_hosts,
                options: saved.target.options.clone(),
            },
            texts,
        }
    }

    /// Takes over what a URL says. Keeps the other choices while they still work.
    pub fn import(&self, spec: &Spec) -> Self {
        let sign_in = match spec.sign_in {
            SignIn::None => self.picked.sign_in,
            SignIn::Password => Some(SignInKind::Password),
            SignIn::AwsIam { .. } => Some(SignInKind::AwsIam),
        };
        let profile = match &spec.sign_in {
            SignIn::AwsIam { profile, .. } => Some(profile.clone()),
            SignIn::None | SignIn::Password => None,
        };
        let typed = target_texts(&spec.target, &spec.tls);
        let imported = Self {
            origin: self.origin.clone(),
            picked: Picked {
                tls: (&spec.tls).into(),
                sign_in,
                profile: self.picked.profile.clone().or(profile),
                read_from: ReadFrom::Writer,
                fallback: ReaderUnavailable::Fail,
                discover_hosts: spec.target.discover_hosts,
                options: spec.target.options.clone(),
                ..self.picked.clone()
            },
            texts: Texts {
                hosts: typed.hosts,
                reader: String::new(),
                user: typed.user,
                database: typed.database,
                root_certificate: typed.root_certificate,
                ..self.texts.clone()
            },
        }
        .with_engine(Arc::clone(&spec.engine));
        if imported.refusal().is_none() {
            return imported;
        }
        Self {
            picked: Picked {
                sign_in: Some(spec.sign_in.kind()).filter(|kind| *kind != SignInKind::None),
                route: RouteKind::Direct,
                ..imported.picked.clone()
            },
            ..imported
        }
    }

    /// Keeps what the other engine can do too.
    pub fn with_engine(&self, engine: Arc<dyn Engine>) -> Self {
        let descriptor = engine.descriptor();
        let sign_in = self.picked.sign_in;
        let route = self.picked.route;
        Self {
            picked: Picked {
                sign_in: sign_in.filter(|kind| descriptor.sign_ins.contains(kind)),
                route: match descriptor.routes.contains(&route) {
                    true => route,
                    false => RouteKind::Direct,
                },
                engine,
                ..self.picked.clone()
            },
            ..self.clone()
        }
    }

    /// What is missing is left empty. [`Draft::gap`] says what that is.
    pub fn connection(&self) -> Connection {
        Connection {
            id: self.origin.id,
            folder: self.picked.folder,
            position: self.origin.position,
            name: self.name(),
            engine: self.picked.engine.descriptor().id.clone(),
            environment: self.environment(),
            read_only: self.picked.access == Access::ReadOnly,
            target: Target {
                hosts: self.hosts().unwrap_or_default(),
                reader: self.reader(),
                discover_hosts: self.picked.discover_hosts,
                user: filled(&self.texts.user),
                database: filled(&self.texts.database),
                options: self.picked.target_options(),
            },
            sign_in: self.sign_in_details(),
            route: self.route_details(),
            tls: match self.picked.tls {
                TlsKind::Off => Tls::Off,
                TlsKind::Unverified => Tls::Unverified,
                TlsKind::Verified => Tls::Verified {
                    root_certificate: self.path(&self.texts.root_certificate),
                },
            },
        }
    }

    fn sign_in_details(&self) -> SignIn {
        match self.sign_in() {
            SignInKind::None => SignIn::None,
            SignInKind::Password => SignIn::Password,
            SignInKind::AwsIam => SignIn::AwsIam {
                profile: self.picked.profile.clone().unwrap_or_default(),
                region: match self.picked.engine.descriptor().iam_region {
                    IamRegion::Used => self.region(),
                    IamRegion::Unused => None,
                },
            },
        }
    }

    fn route_details(&self) -> Route {
        match self.picked.route {
            RouteKind::Direct => Route::Direct,
            RouteKind::Ssh => {
                let HostPort { host, port } = self.ssh_host().unwrap_or(HostPort {
                    host: String::new(),
                    port: 0,
                });
                Route::Ssh {
                    host,
                    port,
                    user: self.texts.ssh_user.trim().to_owned(),
                    key: self.path(&self.texts.ssh_key),
                }
            }
            RouteKind::AwsSsm => Route::AwsSsm {
                instance: self.texts.instance.trim().to_owned(),
                profile: self.tunnel_profile().unwrap_or_default().to_owned(),
                region: self.tunnel_region().unwrap_or_default(),
            },
        }
    }

    pub fn sign_in(&self) -> SignInKind {
        let followed = match filled(&self.texts.user) {
            Some(_) => SignInKind::Password,
            None => self.plain_sign_in(),
        };
        self.picked.sign_in.unwrap_or(followed)
    }

    /// `None`, or the first way there is when the engine cannot go without one.
    pub fn plain_sign_in(&self) -> SignInKind {
        let offered = self.picked.engine.descriptor().sign_ins;
        let first = offered.first().copied().unwrap_or(SignInKind::None);
        match offered.contains(&SignInKind::None) {
            true => SignInKind::None,
            false => first,
        }
    }

    /// The one that signs in, unless another is picked.
    pub fn tunnel_profile(&self) -> Option<&str> {
        let own = match self.sign_in() {
            SignInKind::AwsIam => self.picked.tunnel_profile.as_deref(),
            SignInKind::None | SignInKind::Password => None,
        };
        own.or(self.picked.profile.as_deref())
    }

    pub fn environment(&self) -> Environment {
        let is_production = |text: &str| text.to_ascii_lowercase().contains("prod");
        let followed = match is_production(&self.name())
            || is_production(&self.texts.hosts)
            || self.read_from() == ReadFrom::Address && is_production(&self.texts.reader)
        {
            true => Environment::Production,
            false => Environment::Development,
        };
        self.picked.environment.unwrap_or(followed)
    }

    pub fn name(&self) -> String {
        filled(&self.texts.name)
            .or_else(|| self.suggested_name())
            .unwrap_or_default()
    }

    /// Used while no other name is typed.
    pub fn suggested_name(&self) -> Option<String> {
        filled(&self.texts.database).or_else(|| Some(self.hosts()?.first()?.host.clone()))
    }

    /// `None` when there are none, or one of them is not a host.
    pub fn hosts(&self) -> Option<Vec<HostPort>> {
        let default_port = self.picked.engine.descriptor().default_port;
        let hosts = self.texts.hosts.split(',');
        hosts.map(|host| host_port(host, default_port)).collect()
    }

    /// Port 0 leaves it to the SSH config.
    pub fn ssh_host(&self) -> Option<HostPort> {
        host_port(&self.texts.ssh_host, 0)
    }

    pub fn region(&self) -> Option<String> {
        filled(&self.texts.region).or_else(|| self.region_of_host())
    }

    pub fn tunnel_region(&self) -> Option<String> {
        filled(&self.texts.tunnel_region).or_else(|| self.region())
    }

    pub fn region_of_host(&self) -> Option<String> {
        region_of(&self.hosts()?.first()?.host)
    }

    fn path(&self, text: &str) -> Option<PathBuf> {
        let text = filled(text)?;
        Some(match text.strip_prefix("~/") {
            Some(below) => self.origin.home.join(below),
            None => text.into(),
        })
    }
}

/// The region to show after the host changed. One that somebody typed stays.
pub fn followed_region(before: &Draft, now: &Draft) -> Option<String> {
    let (old, new) = (before.region_of_host(), now.region_of_host());
    let shown = filled(&before.texts.region);
    let is_typed = shown.is_some() && shown != old;
    (old != new && !is_typed).then(|| new.unwrap_or_default())
}

/// Fills in the fields of the route. Returns the profile it has for itself too.
fn with_route(texts: Texts<String>, route: &Route) -> (Texts<String>, Option<String>) {
    match route {
        Route::Direct => (texts, None),
        Route::Ssh {
            host,
            port,
            user,
            key,
        } => {
            let texts = Texts {
                ssh_host: match port {
                    0 => bracketed(host),
                    port => format!("{}:{port}", bracketed(host)),
                },
                ssh_user: user.clone(),
                ssh_key: key.as_deref().map(path_text).unwrap_or_default(),
                ..texts
            };
            (texts, None)
        }
        Route::AwsSsm {
            instance, profile, ..
        } => {
            let texts = Texts {
                instance: instance.clone(),
                ..texts
            };
            (texts, Some(profile.clone()))
        }
    }
}

/// One region for everything, unless signing in and the tunnel really use different ones.
fn with_regions(texts: Texts<String>, saved: &Connection) -> Texts<String> {
    let of_host = || region_of(&saved.target.hosts.first()?.host);
    let of_sign_in = match &saved.sign_in {
        SignIn::None | SignIn::Password => None,
        SignIn::AwsIam { region, .. } => Some(region.clone().or_else(of_host)),
    };
    let of_tunnel = match &saved.route {
        Route::Direct | Route::Ssh { .. } => None,
        Route::AwsSsm { region, .. } => Some(region.clone()),
    };
    let (region, tunnel_region) = match (of_sign_in, of_tunnel) {
        (Some(region), Some(tunnel)) if region.as_ref() != Some(&tunnel) => (region, Some(tunnel)),
        (_, Some(region)) => (Some(region), None),
        (Some(region), None) => (region, None),
        (None, None) => (of_host(), None),
    };
    Texts {
        region: region.unwrap_or_default(),
        tunnel_region: tunnel_region.unwrap_or_default(),
        ..texts
    }
}

fn target_texts(target: &Target, tls: &Tls) -> Texts<String> {
    let address = |it: &HostPort| format!("{}:{}", bracketed(&it.host), it.port);
    let hosts: Vec<_> = target.hosts.iter().map(address).collect();
    let root_certificate = match tls {
        Tls::Verified {
            root_certificate: Some(path),
        } => path_text(path),
        Tls::Verified {
            root_certificate: None,
        }
        | Tls::Unverified
        | Tls::Off => String::new(),
    };
    Texts {
        hosts: hosts.join(", "),
        reader: ReadFrom::address(target).map(address).unwrap_or_default(),
        user: target.user.clone().unwrap_or_default(),
        database: target.database.clone().unwrap_or_default(),
        root_certificate,
        ..Texts::default()
    }
}

fn path_text(path: &Path) -> String {
    path.display().to_string()
}

pub fn filled(text: &str) -> Option<String> {
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_owned())
}

/// An IPv6 address needs brackets before a port can follow it.
fn bracketed(host: &str) -> String {
    match host.contains(':') {
        true => format!("[{host}]"),
        false => host.to_owned(),
    }
}

pub(super) fn host_port(text: &str, default_port: u16) -> Option<HostPort> {
    let text = text.trim();
    let (host, port) = match (text.strip_prefix('['), text.split_once(':')) {
        (Some(rest), _) => {
            let (host, after) = rest.split_once(']')?;
            match after {
                "" => (host, None),
                _ => (host, Some(after.strip_prefix(':')?)),
            }
        }
        (None, Some((host, port))) if !port.contains(':') => (host, Some(port)),
        // More than one colon without brackets is an IPv6 address without a port.
        (None, _) => (text, None),
    };
    let port = match port {
        Some(port) => port.parse::<NonZeroU16>().ok()?.get(),
        None => default_port,
    };
    let is_host =
        !host.is_empty() && !host.contains(|it: char| it.is_whitespace() || "/@?#".contains(it));
    is_host.then(|| HostPort {
        host: host.to_owned(),
        port,
    })
}
