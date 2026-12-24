use std::time::Duration;

use datawicket_aws::region_of;
use datawicket_core::{
    connection::{Connection, Route, RouteKind, SignIn, Tls},
    engine::EngineDescriptor,
};
use datawicket_runtime::{ConnectionError, ConnectionState, PassedStep, Step};
use datawicket_ui::Progress;
use time::OffsetDateTime;

use super::choices::route_label;
use crate::console::{SHOWN_AFTER, time_taken};

/// A test of a connection, from start to end.
pub struct Steps {
    engine: &'static str,
    /// What the certificate has to match.
    host: &'static str,
    planned: Vec<Planned>,
    passed: Vec<Passed>,
    pub outcome: Outcome,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Planned {
    AwsSession { profile: String },
    Tunnel(RouteKind),
    Certificate,
    SignIn,
}

pub struct Passed {
    pub step: PassedStep,
    pub took: Duration,
}

#[derive(Debug)]
pub enum Outcome {
    Running,
    Passed,
    Failed(ConnectionError),
}

/// What the clock says while the steps are shown.
#[derive(Debug, Clone, Copy)]
pub struct Moment {
    pub now: OffsetDateTime,
    /// How long the step that has not finished has been going.
    pub waited: Duration,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StepLine {
    pub step: Step,
    pub label: String,
    pub progress: Progress,
    pub detail: Option<String>,
}

impl Planned {
    fn is_done_by(&self, step: &PassedStep) -> bool {
        match (self, step) {
            (Self::AwsSession { profile }, PassedStep::AwsSession { profile: other, .. }) => {
                profile == other
            }
            (Self::Tunnel(_), PassedStep::Tunnel)
            | (Self::Certificate, PassedStep::Certificate)
            | (Self::SignIn, PassedStep::SignIn(_)) => true,
            (
                Self::AwsSession { .. } | Self::Tunnel(_) | Self::Certificate | Self::SignIn,
                PassedStep::AwsSession { .. }
                | PassedStep::Tunnel
                | PassedStep::Certificate
                | PassedStep::SignIn(_),
            ) => false,
        }
    }

    fn step(&self) -> Step {
        match self {
            Self::AwsSession { .. } => Step::AwsSession,
            Self::Tunnel(_) => Step::Tunnel,
            Self::Certificate => Step::Certificate,
            Self::SignIn => Step::SignIn,
        }
    }
}

fn planned(connection: &Connection) -> Vec<Planned> {
    let signs_in = match &connection.sign_in {
        SignIn::AwsIam { profile, .. } => Some(profile),
        SignIn::None | SignIn::Password => None,
    };
    let opens_tunnel = match &connection.route {
        Route::AwsSsm { profile, .. } => Some(profile),
        Route::Direct | Route::Ssh { .. } => None,
    };
    let sessions = signs_in
        .into_iter()
        .chain(opens_tunnel.filter(|profile| Some(*profile) != signs_in))
        .map(|profile| Planned::AwsSession {
            profile: profile.clone(),
        });
    let tunnel = match connection.route.kind() {
        RouteKind::Direct => None,
        route @ (RouteKind::Ssh | RouteKind::AwsSsm) => Some(Planned::Tunnel(route)),
    };
    let certificate = match connection.tls {
        Tls::Verified { .. } => Some(Planned::Certificate),
        Tls::Off | Tls::Unverified => None,
    };
    sessions
        .chain(tunnel)
        .chain(certificate)
        .chain([Planned::SignIn])
        .collect()
}

impl Steps {
    pub fn new(connection: &Connection, engine: &EngineDescriptor) -> Self {
        let is_rds = connection
            .target
            .hosts
            .iter()
            .any(|host| region_of(&host.host).is_some());
        Self {
            engine: engine.name,
            host: match is_rds {
                true => "the RDS host",
                false => "the host",
            },
            planned: planned(connection),
            passed: vec![],
            outcome: Outcome::Running,
        }
    }

    pub fn pass(&mut self, passed: Passed) {
        self.passed.push(passed);
    }

    pub fn lines(&self, moment: Moment) -> Vec<StepLine> {
        let open = self
            .planned
            .iter()
            .position(|planned| self.passed_as(planned).is_none());
        self.planned
            .iter()
            .enumerate()
            .filter_map(|(index, planned)| match self.passed_as(planned) {
                Some(passed) => Some(self.done((planned, passed), moment.now)),
                None if open == Some(index) => self.next(planned, moment.waited),
                None => self.waiting(planned),
            })
            .collect()
    }

    fn passed_as(&self, planned: &Planned) -> Option<&Passed> {
        self.passed
            .iter()
            .find(|passed| planned.is_done_by(&passed.step))
    }

    fn done(
        &self,
        (planned, Passed { step, took }): (&Planned, &Passed),
        now: OffsetDateTime,
    ) -> StepLine {
        let (label, detail) = match step {
            PassedStep::AwsSession { expires_at, .. } => (
                "AWS session is valid".to_owned(),
                expires_at.map(|at| time_left(at - now)),
            ),
            PassedStep::Tunnel => {
                let route = self.tunnel_name();
                let label = format!("Tunnel open through {route}");
                (label, Some(time_taken(*took)))
            }
            PassedStep::Certificate => (format!("Certificate matches {}", self.host), None),
            PassedStep::SignIn(server) => {
                // Some servers put the name of their package behind the number.
                let version = server.version.split(' ').next().unwrap_or_default();
                let name = server.signed_in_as.as_deref();
                let name = name.map(|name| format!(" as {name}")).unwrap_or_default();
                let label = format!("Signed in to {} {version}{name}", self.engine);
                (label, Some(time_taken(*took)))
            }
        };
        StepLine {
            step: planned.step(),
            label,
            progress: Progress::Done,
            detail,
        }
    }

    fn tunnel_name(&self) -> &'static str {
        let route = self.planned.iter().find_map(|planned| match planned {
            Planned::Tunnel(route) => Some(tunnel_name(*route)),
            Planned::AwsSession { .. } | Planned::Certificate | Planned::SignIn => None,
        });
        route.unwrap_or_default()
    }

    /// The first step that has not passed.
    fn next(&self, planned: &Planned, waited: Duration) -> Option<StepLine> {
        match &self.outcome {
            Outcome::Running => Some(StepLine {
                detail: (waited >= SHOWN_AFTER).then(|| time_taken(waited)),
                ..self.waiting(planned)?
            }),
            Outcome::Failed(error)
                if !needs_aws_sign_in(error) && error.step() == Some(planned.step()) =>
            {
                Some(StepLine {
                    step: planned.step(),
                    label: self.failed_label(planned),
                    progress: Progress::Failed,
                    detail: None,
                })
            }
            Outcome::Failed(_) | Outcome::Passed => self.waiting(planned),
        }
    }

    fn waiting(&self, planned: &Planned) -> Option<StepLine> {
        let waits_for_aws = match &self.outcome {
            Outcome::Running | Outcome::Passed => false,
            Outcome::Failed(error) => needs_aws_sign_in(error),
        };
        let label = match planned {
            // The message about signing in says this already.
            Planned::AwsSession { .. } if waits_for_aws => return None,
            Planned::AwsSession { .. } => "Check the AWS session".to_owned(),
            Planned::Tunnel(route) => format!("Open a tunnel through {}", tunnel_name(*route)),
            Planned::Certificate => format!("Check the certificate of {}", self.host),
            Planned::SignIn => format!("Sign in to {}", self.engine),
        };
        Some(StepLine {
            step: planned.step(),
            label,
            progress: Progress::Waiting,
            detail: waits_for_aws.then(|| "waiting for AWS".to_owned()),
        })
    }

    fn failed_label(&self, planned: &Planned) -> String {
        match planned {
            Planned::AwsSession { profile } => format!("No AWS session for {profile}"),
            Planned::Tunnel(route) => format!("No tunnel through {}", tunnel_name(*route)),
            Planned::Certificate => format!("Certificate does not match {}", self.host),
            Planned::SignIn => format!("Not signed in to {}", self.engine),
        }
    }
}

fn needs_aws_sign_in(error: &ConnectionError) -> bool {
    matches!(
        ConnectionState::from(error),
        ConnectionState::NeedsAwsSignIn { .. }
    )
}

fn tunnel_name(route: RouteKind) -> &'static str {
    match route {
        RouteKind::Direct | RouteKind::Ssh => route_label(route),
        RouteKind::AwsSsm => "SSM",
    }
}

fn time_left(left: time::Duration) -> String {
    match left.whole_hours() {
        ..=0 => format!("{} min left", left.whole_minutes().max(0)),
        hours => format!("{hours} h left"),
    }
}

#[cfg(test)]
mod tests {
    use datawicket_aws::AwsError;
    use datawicket_core::{
        connection::{EngineId, Environment, HostPort},
        engine::{Engine, EngineError, ServerInfo},
    };
    use datawicket_postgres::PostgresEngine;
    use time::macros::datetime;

    use super::*;
    use crate::test_world::connection;

    const NOW: OffsetDateTime = datetime!(2026-01-02 03:04 UTC);

    fn through_ssm() -> Steps {
        let mut wanted = connection(Environment::Production);
        wanted.engine = EngineId("postgres".to_owned());
        wanted.target.hosts = vec![HostPort {
            host: "shop.abc123.eu-west-1.rds.amazonaws.com".to_owned(),
            port: 5432,
        }];
        wanted.sign_in = SignIn::AwsIam {
            profile: "shop-prod-reader".to_owned(),
            region: None,
        };
        wanted.route = Route::AwsSsm {
            instance: "i-0a12bc34de56f7890".to_owned(),
            profile: "shop-prod-reader".to_owned(),
            region: "eu-west-1".to_owned(),
        };
        wanted.tls = Tls::Verified {
            root_certificate: None,
        };
        Steps::new(&wanted, PostgresEngine::default().descriptor())
    }

    fn passed(count: usize) -> Steps {
        let mut steps = through_ssm();
        let all = [
            PassedStep::AwsSession {
                profile: "shop-prod-reader".to_owned(),
                expires_at: Some(datetime!(2026-01-02 09:30 UTC)),
            },
            PassedStep::Tunnel,
            PassedStep::Certificate,
            PassedStep::SignIn(ServerInfo {
                version: "18.1 (Debian 18.1-1)".to_owned(),
                signed_in_as: Some("reader".to_owned()),
            }),
        ];
        for (step, took) in all.into_iter().zip([20, 1_900, 0, 64]).take(count) {
            let took = Duration::from_millis(took);
            steps.pass(Passed { step, took });
        }
        steps
    }

    /// `+` passed, `.` waits and `x` failed.
    fn shown(steps: &Steps, waited: u64) -> Vec<String> {
        let moment = Moment {
            now: NOW,
            waited: Duration::from_millis(waited),
        };
        let lines = steps.lines(moment).into_iter().map(|line| {
            let mark = match line.progress {
                Progress::Done => '+',
                Progress::Waiting => '.',
                Progress::Failed => 'x',
            };
            let detail = line.detail.map(|it| format!(" ({it})")).unwrap_or_default();
            format!("{mark} {}{detail}", line.label)
        });
        lines.collect()
    }

    #[test]
    fn every_step_that_passed_says_what_it_found() {
        let mut steps = passed(4);
        steps.outcome = Outcome::Passed;
        assert_eq!(
            shown(&steps, 0),
            [
                "+ AWS session is valid (6 h left)",
                "+ Tunnel open through SSM (1.9 s)",
                "+ Certificate matches the RDS host",
                "+ Signed in to Postgres 18.1 as reader (64 ms)",
            ]
        );
    }

    #[test]
    fn the_step_in_progress_shows_its_time_once_that_is_worth_it() {
        for (waited, tunnel) in [
            (199, ". Open a tunnel through SSM"),
            (1_500, ". Open a tunnel through SSM (1.5 s)"),
        ] {
            assert_eq!(
                shown(&passed(1), waited),
                [
                    "+ AWS session is valid (6 h left)",
                    tunnel,
                    ". Check the certificate of the RDS host",
                    ". Sign in to Postgres",
                ]
            );
        }
    }

    #[test]
    fn a_failure_marks_its_own_step() {
        let unreachable = EngineError::Unreachable {
            host: "db".to_owned(),
        };
        let certificate = EngineError::Certificate {
            host: "db".to_owned(),
        };
        let expired = AwsError::SessionExpired {
            profile: "shop-prod-reader".to_owned(),
        };
        let failed = |step| (step, Progress::Failed);
        let waiting = |step| (step, Progress::Waiting);
        let cases = [
            (3, unreachable.into(), vec![failed(Step::SignIn)]),
            (
                2,
                certificate.into(),
                vec![failed(Step::Certificate), waiting(Step::SignIn)],
            ),
            // The message about signing in stands for the first step.
            (
                0,
                ConnectionError::from(expired),
                [Step::Tunnel, Step::Certificate, Step::SignIn]
                    .map(waiting)
                    .to_vec(),
            ),
        ];
        for (count, error, rest) in cases {
            let mut steps = passed(count);
            steps.outcome = Outcome::Failed(error);
            let moment = Moment {
                now: NOW,
                waited: Duration::ZERO,
            };
            let lines = steps.lines(moment).into_iter().skip(count);
            let lines: Vec<_> = lines.map(|line| (line.step, line.progress)).collect();
            assert_eq!(lines, rest);
        }
    }

    #[test]
    fn time_left_is_in_hours_until_the_last_one() {
        for (left, text) in [
            (time::Duration::hours(8), "8 h left"),
            (time::Duration::minutes(119), "1 h left"),
            (time::Duration::minutes(59), "59 min left"),
            (time::Duration::seconds(-5), "0 min left"),
        ] {
            assert_eq!(time_left(left), text);
        }
    }
}
