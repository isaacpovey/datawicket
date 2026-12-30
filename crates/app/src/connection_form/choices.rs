use std::fmt::{self, Display, Formatter};

use datawicket_core::{
    connection::{Environment, RouteKind, SignInKind},
    engine::{IamRegion, SpecError},
};

use super::{
    address::Spec,
    draft::{Draft, Picked, Texts, TlsKind},
};

/// Something offered next to others, of which one is picked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Choice {
    SignIn(SignInKind),
    Route(RouteKind),
    Tls(TlsKind),
}

/// What two choices can disagree about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Factor {
    SignIn,
    Route,
    Tls,
    Hosts,
    Options,
    User,
}

const FACTORS: [Factor; 6] = [
    Factor::SignIn,
    Factor::Route,
    Factor::Tls,
    Factor::Hosts,
    Factor::Options,
    Factor::User,
];

/// Why a choice does not go with the others.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Clash {
    SignIn(SignInKind),
    Route(RouteKind),
    NeedsCheckedCertificate,
    NeedsTlsOff,
    NeedsSingleHost,
    NeedsNoUser,
    /// An option in the URL asks for something else.
    Option(String),
    /// The URL signs in in another way.
    UrlSignIn,
    /// Several settings together.
    Settings,
}

impl Display for Clash {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::SignIn(kind) => write!(f, "Does not work with {}", sign_in_label(*kind)),
            Self::Route(kind) => write!(f, "Does not work through {}", route_label(*kind)),
            Self::NeedsCheckedCertificate => f.write_str("Only with a checked certificate"),
            Self::NeedsTlsOff => f.write_str("Only with TLS off"),
            Self::NeedsSingleHost => f.write_str("Only for a single host"),
            Self::NeedsNoUser => f.write_str("Only without a user name"),
            Self::Option(name) => {
                write!(f, "The option {name} in the URL asks for something else")
            }
            Self::UrlSignIn => f.write_str("The URL asks for another way to sign in"),
            Self::Settings => f.write_str("Does not work with the other settings"),
        }
    }
}

const MISSING_REGION: &str = "Fill in the region, such as eu-west-1";

/// Any host will do while none is filled in.
const STAND_IN_HOST: &str = "localhost";

pub fn sign_in_label(kind: SignInKind) -> &'static str {
    match kind {
        SignInKind::None => "None",
        SignInKind::Password => "Password",
        SignInKind::AwsIam => "AWS IAM",
    }
}

pub fn route_label(kind: RouteKind) -> &'static str {
    match kind {
        RouteKind::Direct => "Direct",
        RouteKind::Ssh => "SSH",
        RouteKind::AwsSsm => "AWS SSM",
    }
}

pub fn tls_label(kind: TlsKind) -> &'static str {
    match kind {
        TlsKind::Off => "Off",
        TlsKind::Unverified => "Not checked",
        TlsKind::Verified => "Checked",
    }
}

pub fn environment_label(environment: Environment) -> &'static str {
    match environment {
        Environment::Development => "Development",
        Environment::Staging => "Staging",
        Environment::Production => "Production",
    }
}

impl Draft {
    pub fn with(&self, choice: Choice) -> Self {
        let picked = self.picked.clone();
        let picked = match choice {
            Choice::SignIn(kind) => Picked {
                sign_in: Some(kind),
                ..picked
            },
            Choice::Route(route) => Picked { route, ..picked },
            Choice::Tls(tls) => Picked { tls, ..picked },
        };
        Self {
            picked,
            ..self.clone()
        }
    }

    /// Why the engine cannot do this combination, whatever is still missing.
    pub fn refusal(&self) -> Option<SpecError> {
        let mut connection = self.connection();
        if connection.target.hosts.is_empty() {
            connection.target = self.with_any_host().connection().target;
        }
        match self.picked.engine.validate(&connection).err()? {
            SpecError::UnknownUrl | SpecError::MissingRegion | SpecError::MissingUser => None,
            error @ (SpecError::SignIn(_)
            | SpecError::Route(_)
            | SpecError::NeedsVerifiedTls
            | SpecError::EmbeddedCredentials
            | SpecError::ConflictingOption(_)) => Some(error),
        }
    }

    fn with_any_host(&self) -> Self {
        Self {
            texts: Texts {
                hosts: STAND_IN_HOST.to_owned(),
                ..self.texts.clone()
            },
            ..self.clone()
        }
    }

    /// `None` when the choice goes with the others.
    pub fn why_not(&self, choice: Choice) -> Option<Clash> {
        let wanted = self.with(choice);
        wanted.refusal()?;
        let clash = wanted
            .culprit(choice)
            .map(|(factor, error)| wanted.clash(factor, error));
        Some(clash.unwrap_or(Clash::Settings))
    }

    /// The first thing the choice does not work with, even when nothing else is in its way.
    fn culprit(&self, choice: Choice) -> Option<(Factor, SpecError)> {
        let basic = self.basic(choice);
        FACTORS.into_iter().find_map(|factor| {
            let error = basic.with_factor(factor, self).refusal()?;
            Some((factor, error))
        })
    }

    /// The choice alone, with nothing else that could be in its way.
    fn basic(&self, choice: Choice) -> Self {
        let plain = Self {
            picked: Picked {
                sign_in: Some(self.plain_sign_in()),
                route: RouteKind::Direct,
                tls: TlsKind::Verified,
                discover_hosts: false,
                options: vec![],
                ..self.picked.clone()
            },
            texts: Texts {
                user: String::new(),
                ..self.texts.clone()
            },
            ..self.clone()
        }
        .with_any_host()
        .with(choice);
        match (choice, plain.refusal()) {
            (Choice::SignIn(_) | Choice::Route(_), Some(_)) => {
                plain.with(Choice::Tls(TlsKind::Off))
            }
            (Choice::Tls(_), _) | (_, None) => plain,
        }
    }

    fn with_factor(&self, factor: Factor, from: &Self) -> Self {
        let picked = self.picked.clone();
        match factor {
            Factor::SignIn => self.with(Choice::SignIn(from.sign_in())),
            Factor::Route => self.with(Choice::Route(from.picked.route)),
            Factor::Tls => self.with(Choice::Tls(from.picked.tls)),
            Factor::Hosts => Self {
                picked: Picked {
                    discover_hosts: from.picked.discover_hosts,
                    ..picked
                },
                texts: Texts {
                    hosts: from.texts.hosts.clone(),
                    ..self.texts.clone()
                },
                ..self.clone()
            },
            Factor::Options => Self {
                picked: Picked {
                    options: from.picked.options.clone(),
                    ..picked
                },
                ..self.clone()
            },
            Factor::User => Self {
                texts: Texts {
                    user: from.texts.user.clone(),
                    ..self.texts.clone()
                },
                ..self.clone()
            },
        }
    }

    fn clash(&self, factor: Factor, error: SpecError) -> Clash {
        match factor {
            Factor::SignIn => Clash::SignIn(self.sign_in()),
            Factor::Route => Clash::Route(self.picked.route),
            Factor::Tls => match self.picked.tls {
                TlsKind::Off | TlsKind::Unverified => Clash::NeedsCheckedCertificate,
                TlsKind::Verified => Clash::NeedsTlsOff,
            },
            Factor::Hosts => Clash::NeedsSingleHost,
            Factor::Options => match error {
                SpecError::ConflictingOption(name) => Clash::Option(name),
                SpecError::UnknownUrl
                | SpecError::SignIn(_)
                | SpecError::Route(_)
                | SpecError::NeedsVerifiedTls
                | SpecError::EmbeddedCredentials
                | SpecError::MissingRegion
                | SpecError::MissingUser => Clash::UrlSignIn,
            },
            Factor::User => Clash::NeedsNoUser,
        }
    }

    /// The routes worth showing. Leaves out what the address itself rules out, because nothing
    /// else in the form can change that.
    pub fn routes(&self) -> Vec<RouteKind> {
        let offered = self.picked.engine.descriptor().routes.iter().copied();
        offered
            .filter(|route| {
                let choice = Choice::Route(*route);
                let is_ruled_out = self
                    .basic(choice)
                    .with_factor(Factor::Hosts, self)
                    .refusal()
                    .is_some();
                *route == self.picked.route || !is_ruled_out
            })
            .collect()
    }
}

/// One thing to fill in or pick, with a label above it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Field {
    Engine,
    Hosts,
    Reader,
    ReaderHost,
    User,
    Tls,
    RootCertificate,
    SignIn,
    Route,
    Password,
    Profile,
    Region,
    TunnelRegion,
    Instance,
    SshHost,
    SshUser,
    SshKey,
    Database,
}

impl Draft {
    /// In reading order, two in a row. What the URL in the box already shows is left out.
    pub fn fields(&self, url: Option<&Spec>) -> Vec<Field> {
        let address = match url {
            None => vec![
                Field::Engine,
                Field::Tls,
                Field::Hosts,
                Field::RootCertificate,
            ],
            Some(spec) if TlsKind::from(&spec.tls) == TlsKind::Verified => vec![],
            Some(_) => vec![Field::Tls],
        };
        let needs_certificate = self.picked.tls == TlsKind::Verified;
        let has_routes = self.routes().len() > 1;
        let fields: Vec<_> = address
            .into_iter()
            .filter(|field| *field != Field::RootCertificate || needs_certificate)
            .chain([Field::SignIn])
            .chain(has_routes.then_some(Field::Route))
            .chain(self.needs_user(url).then_some(Field::User))
            .chain(self.sign_in_fields())
            .chain(self.route_fields())
            .collect();
        let has_database = url.is_some_and(|spec| spec.target.database.is_some());
        // One the URL shows only fills a gap at the end of the last row.
        match has_database && fields.len().is_multiple_of(2) {
            true => fields,
            false => fields.into_iter().chain([Field::Database]).collect(),
        }
    }

    fn needs_user(&self, url: Option<&Spec>) -> bool {
        let is_shown = url.is_some_and(|spec| spec.target.user.is_some());
        let some_user = Self {
            texts: Texts {
                user: "user".to_owned(),
                ..self.texts.clone()
            },
            ..self.clone()
        };
        let is_allowed = some_user.refusal() != Some(SpecError::EmbeddedCredentials);
        let is_used = url.is_none() || self.sign_in() != SignInKind::None;
        !is_shown && is_allowed && is_used
    }

    fn sign_in_fields(&self) -> Vec<Field> {
        match self.sign_in() {
            SignInKind::None => vec![],
            SignInKind::Password => vec![Field::Password],
            SignInKind::AwsIam => match self.picked.engine.descriptor().iam_region {
                IamRegion::Used => vec![Field::Profile, Field::Region],
                IamRegion::Unused => vec![Field::Profile],
            },
        }
    }

    fn route_fields(&self) -> Vec<Field> {
        let known = self.sign_in_fields();
        let fields = match self.picked.route {
            RouteKind::Direct => vec![],
            RouteKind::Ssh => vec![Field::SshHost, Field::SshUser, Field::SshKey],
            RouteKind::AwsSsm if self.picked.has_tunnel_region => {
                vec![Field::Profile, Field::TunnelRegion, Field::Instance]
            }
            RouteKind::AwsSsm => vec![Field::Profile, Field::Region, Field::Instance],
        };
        fields
            .into_iter()
            .filter(|field| !known.contains(field))
            .collect()
    }
}

/// Something that has to be put right before the connection can be tested or saved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Gap {
    pub field: Field,
    pub advice: String,
}

/// What the form knows about the password, without the password itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PasswordBox {
    Empty,
    Filled,
    /// Empty, but one is saved for this connection.
    Saved,
}

impl Draft {
    /// The first of them, from the top of the form.
    pub fn gap(&self, password: PasswordBox) -> Option<Gap> {
        let (field, advice) = self
            .unfilled(password)
            .or_else(|| self.missing_reader())
            .or_else(|| self.mistake())?;
        Some(Gap { field, advice })
    }

    fn unfilled(&self, password: PasswordBox) -> Option<(Field, String)> {
        let is_empty = |text: &str| text.trim().is_empty();
        let needs_password =
            self.sign_in() == SignInKind::Password && password == PasswordBox::Empty;
        let fields = [self.sign_in_fields(), self.route_fields()].concat();
        let missing = |field: &Field| match field {
            Field::Password => needs_password.then_some("Fill in the password"),
            Field::Profile => self
                .picked
                .profile
                .is_none()
                .then_some("Choose an AWS profile"),
            Field::Region => self.region().is_none().then_some(MISSING_REGION),
            Field::TunnelRegion => self.tunnel_region().is_none().then_some(MISSING_REGION),
            Field::Instance => {
                is_empty(&self.texts.instance).then_some("Fill in the id, which starts with i-")
            }
            Field::SshHost => self.ssh_host().is_none().then_some("Fill in the SSH host"),
            Field::Engine
            | Field::Hosts
            | Field::Reader
            | Field::ReaderHost
            | Field::User
            | Field::Tls
            | Field::RootCertificate
            | Field::SignIn
            | Field::Route
            | Field::SshUser
            | Field::SshKey
            | Field::Database => None,
        };
        let hosts = match (self.hosts(), is_empty(&self.texts.hosts)) {
            (Some(_), _) => None,
            (None, true) => Some((Field::Hosts, "Fill in the host")),
            (None, false) => Some((Field::Hosts, "Write it as host or host:port")),
        };
        let first = hosts.or_else(|| {
            let mut missing = fields.iter().map(|field| Some((*field, missing(field)?)));
            missing.find_map(|it| it)
        });
        first.map(|(field, advice)| (field, advice.to_owned()))
    }

    /// What the engine has against a form with nothing missing.
    fn mistake(&self) -> Option<(Field, String)> {
        let error = self.picked.engine.validate(&self.connection()).err()?;
        let clash = |field, choice| {
            let clash = self.why_not(choice).unwrap_or(Clash::Settings);
            Some((field, clash.to_string()))
        };
        let sign_in = Choice::SignIn(self.sign_in());
        match error {
            SpecError::MissingUser => Some((Field::User, "Fill in the user name".to_owned())),
            SpecError::MissingRegion => Some((Field::Region, "Fill in the region".to_owned())),
            SpecError::UnknownUrl => Some((Field::Hosts, Clash::Settings.to_string())),
            SpecError::Route(_) => clash(Field::Route, Choice::Route(self.picked.route)),
            SpecError::NeedsVerifiedTls
            | SpecError::SignIn(_)
            | SpecError::EmbeddedCredentials
            | SpecError::ConflictingOption(_) => clash(Field::SignIn, sign_in),
        }
    }
}
