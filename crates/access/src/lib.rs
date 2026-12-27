//! Decides whether an agent may run an operation. No I/O, no database types.
//!
//! The UI shows one table: connection by Read / Change data / High risk.
//! New behaviour goes in as another `AccessRule`, not as another setting.

use std::collections::BTreeSet;

use datawicket_core::{
    connection::{AgentId, Connection, ConnectionId, Environment},
    operation::{Operation, Risk, Trait},
};
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;

/// Ordered from most to least permissive, so `max` is the strictest.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Effect {
    Allow,
    Ask,
    Deny,
}

/// One row of the table on the Agents page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Levels {
    pub read: Effect,
    pub change: Effect,
    pub high: Effect,
}

impl Levels {
    pub fn for_environment(environment: Environment) -> Self {
        let (read, change, high) = match environment {
            Environment::Development => (Effect::Allow, Effect::Allow, Effect::Ask),
            Environment::Staging => (Effect::Allow, Effect::Ask, Effect::Ask),
            Environment::Production => (Effect::Ask, Effect::Ask, Effect::Deny),
        };
        Self { read, change, high }
    }

    pub fn on(self, connection: &Connection) -> Self {
        if connection.read_only {
            Self {
                change: Effect::Deny,
                high: Effect::Deny,
                ..self
            }
        } else {
            self
        }
    }

    pub fn effect(&self, risk: Risk) -> Effect {
        match risk {
            Risk::Read => self.read,
            Risk::Change => self.change,
            Risk::High => self.high,
        }
    }
}

/// "Allow changes for 1 hour" from the approval screen.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TemporaryGrant {
    pub agent: AgentId,
    pub connection: ConnectionId,
    pub up_to: Risk,
    pub until: OffsetDateTime,
}

pub struct Request<'a> {
    pub agent: AgentId,
    pub visible: &'a BTreeSet<ConnectionId>,
    pub connection: ConnectionId,
    pub levels: Levels,
    pub grants: &'a [TemporaryGrant],
    pub operation: &'a Operation,
    pub now: OffsetDateTime,
}

/// Shown to the user as "Why it asked" and to the agent when denied.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    ConnectionHidden,
    DropsDatabase,
    TemporaryGrant,
    ConnectionLevel(Risk),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Decision {
    pub effect: Effect,
    pub reason: Reason,
}

trait AccessRule: Send + Sync {
    /// `None` passes the question to the next rule.
    fn evaluate(&self, request: &Request<'_>) -> Option<Decision>;
}

pub struct Access {
    rules: Vec<Box<dyn AccessRule>>,
}

impl Default for Access {
    fn default() -> Self {
        Self {
            rules: vec![
                Box::new(HiddenConnection),
                Box::new(NeverDropDatabases),
                Box::new(TemporaryGrants),
            ],
        }
    }
}

impl Access {
    /// The first rule with an answer wins. The connection's own levels always answer last.
    pub fn decide(&self, request: &Request<'_>) -> Decision {
        self.rules
            .iter()
            .find_map(|rule| rule.evaluate(request))
            .unwrap_or_else(|| {
                let risk = request.operation.risk;
                Decision {
                    effect: request.levels.effect(risk),
                    reason: Reason::ConnectionLevel(risk),
                }
            })
    }
}

struct HiddenConnection;

impl AccessRule for HiddenConnection {
    fn evaluate(&self, request: &Request<'_>) -> Option<Decision> {
        (!request.visible.contains(&request.connection)).then_some(Decision {
            effect: Effect::Deny,
            reason: Reason::ConnectionHidden,
        })
    }
}

struct NeverDropDatabases;

impl AccessRule for NeverDropDatabases {
    fn evaluate(&self, request: &Request<'_>) -> Option<Decision> {
        request
            .operation
            .traits
            .contains(&Trait::DropsDatabase)
            .then_some(Decision {
                effect: Effect::Deny,
                reason: Reason::DropsDatabase,
            })
    }
}

struct TemporaryGrants;

impl AccessRule for TemporaryGrants {
    fn evaluate(&self, request: &Request<'_>) -> Option<Decision> {
        let risk = request.operation.risk;
        // A grant only skips the question. It never lifts a denial the user has set.
        if risk == Risk::High || request.levels.effect(risk) == Effect::Deny {
            return None;
        }
        request
            .grants
            .iter()
            .any(|grant| {
                grant.agent == request.agent
                    && grant.connection == request.connection
                    && risk <= grant.up_to
                    && request.now < grant.until
            })
            .then_some(Decision {
                effect: Effect::Allow,
                reason: Reason::TemporaryGrant,
            })
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    const NOW: OffsetDateTime = OffsetDateTime::UNIX_EPOCH;

    fn operation(risk: Risk, traits: &[Trait]) -> Operation {
        Operation {
            summary: String::new(),
            source: String::new(),
            risk,
            objects: vec![],
            traits: traits.iter().copied().collect(),
        }
    }

    struct Case {
        visible: bool,
        environment: Environment,
        operation: Operation,
        grant: Option<(Risk, Duration)>,
    }

    fn decide(
        Case {
            visible,
            environment,
            operation,
            grant,
        }: Case,
    ) -> Decision {
        let (agent, connection) = (AgentId::generate(), ConnectionId::generate());
        let visible = visible.then_some(connection).into_iter().collect();
        let grants: Vec<_> = grant
            .map(|(up_to, lasts)| TemporaryGrant {
                agent,
                connection,
                up_to,
                until: NOW + lasts,
            })
            .into_iter()
            .collect();
        Access::default().decide(&Request {
            agent,
            visible: &visible,
            connection,
            levels: Levels::for_environment(environment),
            grants: &grants,
            operation: &operation,
            now: NOW,
        })
    }

    fn case(environment: Environment, risk: Risk) -> Case {
        Case {
            visible: true,
            environment,
            operation: operation(risk, &[]),
            grant: None,
        }
    }

    #[test]
    fn environment_defaults_match_the_agents_page() {
        use Effect::{Allow, Ask, Deny};
        use Environment::{Development, Production, Staging};
        for (environment, expected) in [
            (Development, [Allow, Allow, Ask]),
            (Staging, [Allow, Ask, Ask]),
            (Production, [Ask, Ask, Deny]),
        ] {
            let actual = [Risk::Read, Risk::Change, Risk::High]
                .map(|risk| decide(case(environment, risk)).effect);
            assert_eq!(actual, expected);
        }
    }

    #[test]
    fn hidden_connection_is_denied_even_for_reads() {
        let decision = decide(Case {
            visible: false,
            ..case(Environment::Development, Risk::Read)
        });
        assert_eq!(decision.effect, Effect::Deny);
        assert_eq!(decision.reason, Reason::ConnectionHidden);
    }

    #[test]
    fn dropping_a_database_is_denied_on_development() {
        let decision = decide(Case {
            operation: operation(Risk::High, &[Trait::DropsDatabase]),
            ..case(Environment::Development, Risk::High)
        });
        assert_eq!(decision.effect, Effect::Deny);
    }

    #[test]
    fn temporary_grant_covers_changes_until_it_ends() {
        let hour = Duration::from_secs(3600);
        let with = |risk, lasts| {
            decide(Case {
                grant: Some((Risk::Change, lasts)),
                ..case(Environment::Production, risk)
            })
            .effect
        };
        assert_eq!(with(Risk::Change, hour), Effect::Allow);
        assert_eq!(with(Risk::Read, hour), Effect::Allow);
        assert_eq!(with(Risk::Change, Duration::ZERO), Effect::Ask);
    }

    #[test]
    fn temporary_grant_never_covers_high_risk() {
        let decision = decide(Case {
            grant: Some((Risk::High, Duration::from_secs(3600))),
            ..case(Environment::Staging, Risk::High)
        });
        assert_eq!(decision.effect, Effect::Ask);
    }
}
