//! What the connect sheet and the Agents page say about an agent.

use std::path::Path;

use datawicket_access::{Effect, Levels};
use datawicket_core::{
    agent::{AgentIdentity, ScriptIdentity},
    operation::Risk,
};
use datawicket_link::{LinkError, friendly_name};
use datawicket_runtime::access_lasts;
use datawicket_store::Agent;
use gpui::SharedString;
use time::{Duration, OffsetDateTime};

use super::visible::{shortened, visible, visible_path, without_quotes};
use crate::console::{count, sentence, time_since};

const LONGEST_NAME: usize = 48;

/// Agents with a name of their own, which anybody can give to a program, have it in quotes.
pub fn name_of((identity, name): (&AgentIdentity, &str)) -> SharedString {
    match friendly_name(identity) {
        Some(name) => name.into(),
        None => format!("“{}”", own_name((identity, name))).into(),
    }
}

/// A sentence about an agent, as it is shown and as a screen reader gets it.
#[derive(Debug, PartialEq, Eq)]
pub struct About {
    pub shown: String,
    pub read: String,
    /// What `read` leaves out. Nobody may hear the quotes around a name that the program chose, so
    /// it could go on like something that the app says.
    pub name: Option<String>,
}

impl About {
    /// Where there can only be one label.
    pub fn in_one(&self) -> String {
        match &self.name {
            Some(name) => format!("{} {name}", sentence(&self.read)),
            None => self.read.clone(),
        }
    }
}

/// `in_sentence` gets whom it is about.
pub fn about(
    (identity, name): (&AgentIdentity, &str),
    in_sentence: impl Fn(&str) -> String,
) -> About {
    let name = name_of((identity, name));
    let shown = in_sentence(&name);
    match chose_its_name(identity) {
        true => About {
            shown,
            read: sentence(&in_sentence("this agent")),
            name: Some(format!("Its name, which any program can use: {name}")),
        },
        false => About {
            read: shown.clone(),
            shown,
            name: None,
        },
    }
}

/// What a program says about itself or somebody else.
pub fn in_quotes(words: &str) -> String {
    quoted((words, LONGEST_NAME))
}

/// More than `most` characters lose their middle.
pub fn quoted((words, most): (&str, usize)) -> String {
    format!("“{}”", shortened(&inside_quotes(words), most))
}

/// All of it.
pub fn quoted_in_full(words: &str) -> String {
    format!("“{}”", inside_quotes(words))
}

/// It cannot end the quotes around it.
fn inside_quotes(words: &str) -> String {
    without_quotes(&visible(words))
}

/// `node` says little about an agent that is a script.
fn own_name((identity, name): (&AgentIdentity, &str)) -> String {
    let name = match identity {
        AgentIdentity::Unverified {
            script: Some(script),
            ..
        } => script.path.file_name().map(Path::new),
        AgentIdentity::Unverified { script: None, .. } | AgentIdentity::Verified { .. } => None,
    }
    .map_or_else(|| visible(name), |name| visible_path(name, Path::new("/")));
    shortened(&without_quotes(&name), LONGEST_NAME)
}

/// Whether the name says nothing about who made the program.
pub fn chose_its_name(identity: &AgentIdentity) -> bool {
    friendly_name(identity).is_none()
}

/// For a table.
pub fn identity_in_short((identity, signer): (&AgentIdentity, Option<&str>)) -> String {
    match identity {
        AgentIdentity::Verified { team, .. } => signed_by((team, signer)),
        AgentIdentity::Unverified { script: None, .. } => {
            "Unverified, tied to this exact file".to_owned()
        }
        AgentIdentity::Unverified {
            script: Some(_), ..
        } => "Unverified, tied to this exact script".to_owned(),
    }
}

pub fn identity_in_full((identity, signer): (&AgentIdentity, Option<&str>)) -> String {
    match identity {
        AgentIdentity::Verified { team, .. } => {
            format!("{}, checked by macOS", signed_by((team, signer)))
        }
        AgentIdentity::Unverified { script: None, .. } => {
            "Unverified. Access is tied to this exact file and ends when it changes.".to_owned()
        }
        AgentIdentity::Unverified {
            script: Some(_), ..
        } => "Unverified. Access is tied to this exact script and its interpreter, and ends when \
             either of them changes."
            .to_owned(),
    }
}

fn signed_by((team, signer): (&str, Option<&str>)) -> String {
    match signer {
        Some(signer) => format!("Signed by {}", shortened(&visible(signer), LONGEST_NAME)),
        None => format!("Signed by team {}", shortened(&visible(team), LONGEST_NAME)),
    }
}

/// What the access of a signed agent is tied to.
pub fn signed_as((identifier, team): (&str, &str)) -> String {
    format!("{} ({})", visible(identifier), visible(team))
}

/// What access given to this agent reaches beyond the agent itself.
pub fn reach_of(identity: &AgentIdentity) -> &'static str {
    match identity {
        AgentIdentity::Verified { .. } | AgentIdentity::Unverified { script: None, .. } => {
            "Every program it starts can use this access too."
        }
        AgentIdentity::Unverified {
            script: Some(ScriptIdentity { .. }),
            ..
        } => {
            "Every program it starts can use this access too. It is weaker than for a signed \
             agent: another script of the same interpreter can pass for this one."
        }
    }
}

pub fn lasts_for(identity: &AgentIdentity) -> String {
    let days = access_lasts(identity).whole_days();
    format!("{days} days")
}

pub fn stays_connected(identity: &AgentIdentity) -> String {
    let days = lasts_for(identity);
    format!("Stays connected until you remove it or do not use it for {days}.")
}

/// The list can be scrolled out of view.
pub fn ticked_out_of((ticked, all): (usize, usize)) -> String {
    match ticked {
        0 => "No connection is ticked.".to_owned(),
        1 => format!("1 of {} is ticked.", counted(all)),
        _ => format!("{ticked} of {} are ticked.", counted(all)),
    }
}

/// Why no agent can use the databases, and what the person can do about it.
pub fn cannot_connect(error: &LinkError) -> String {
    let advice = match error {
        LinkError::AnotherCopy => "Quit the other copy, and then open this one again.",
        LinkError::UnsignedApp => "Install DataWicket again.",
        LinkError::SharedFolder | LinkError::Socket(_) => {
            "Quit DataWicket and open it again to try once more."
        }
    };
    let reason = sentence(&error.to_string());
    format!("Agents cannot connect. {reason} {advice}")
}

pub fn has_lapsed((agent, now): (&Agent, OffsetDateTime)) -> bool {
    now - agent.last_used_at >= access_lasts(&agent.identity)
}

/// Right to the hour, because that is how it is saved.
pub fn last_used((at, now): (OffsetDateTime, OffsetDateTime)) -> String {
    match now - at < Duration::HOUR {
        true => "In the last hour".to_owned(),
        false => time_since(at),
    }
}

/// `until` is a time on the person's clock.
pub fn temporarily_allowed(((up_to, levels), until): ((Risk, Levels), &str)) -> String {
    let allowed = match (up_to, levels.read) {
        (Risk::Read, Effect::Allow | Effect::Ask | Effect::Deny) => "read data",
        (Risk::Change | Risk::High, Effect::Ask) => "read and change data",
        (Risk::Change | Risk::High, Effect::Allow | Effect::Deny) => "change data",
    };
    format!("May {allowed} until {until}")
}

/// What the levels mean for the connections that are ticked.
pub fn allowed(ticked: &[(&str, Levels)]) -> String {
    if ticked.is_empty() {
        return "It will see none until you tick one on the Agents page.".to_owned();
    }
    let kinds = [
        ("reading", Number::One, Risk::Read),
        ("changing data", Number::One, Risk::Change),
        ("high risk changes", Number::Many, Risk::High),
    ];
    let mut groups: Vec<Group> = Vec::new();
    for (kind, number, risk) in kinds {
        let effects = ticked.iter().map(|(_, levels)| levels.effect(risk));
        let effects: Vec<_> = effects.collect();
        match groups.last_mut() {
            Some(group) if group.effects == effects => {
                group.kinds.push(kind);
                group.number = Number::Many;
            }
            Some(_) | None => groups.push(Group {
                kinds: vec![kind],
                number,
                effects,
            }),
        }
    }
    let sentences = groups.iter().map(|group| sentence(&group.words(ticked)));
    sentences.collect::<Vec<_>>().join(" ")
}

#[derive(Clone, Copy)]
enum Number {
    One,
    Many,
}

/// Kinds of operations for which the ticked connections are set to the same.
struct Group {
    kinds: Vec<&'static str>,
    number: Number,
    /// One for each ticked connection.
    effects: Vec<Effect>,
}

impl Group {
    fn words(&self, ticked: &[(&str, Levels)]) -> String {
        let effects = [Effect::Allow, Effect::Ask, Effect::Deny].into_iter();
        let parts = effects.filter_map(|effect| {
            let names = ticked.iter().zip(&self.effects);
            let names = names.filter(|(_, it)| **it == effect);
            let names: Vec<_> = names.map(|((name, _), _)| *name).collect();
            let verb = verb((effect, self.number));
            match names[..] {
                [] => None,
                _ if names.len() == ticked.len() => Some(verb.to_owned()),
                [name] if ticked.iter().filter(|(other, _)| *other == name).count() == 1 => {
                    Some(format!("{verb} on {}", shortened(name, LONGEST_NAME)))
                }
                _ => Some(format!("{verb} on {}", counted(names.len()))),
            }
        });
        let parts: Vec<_> = parts.collect();
        format!("{} {}", listed(&self.kinds), listed(&parts))
    }
}

fn verb((effect, number): (Effect, Number)) -> &'static str {
    match (effect, number) {
        (Effect::Allow, Number::One) => "is allowed",
        (Effect::Allow, Number::Many) => "are allowed",
        (Effect::Ask, Number::One) => "asks you first",
        (Effect::Ask, Number::Many) => "ask you first",
        (Effect::Deny, Number::One) => "is denied",
        (Effect::Deny, Number::Many) => "are denied",
    }
}

pub fn counted(connections: usize) -> String {
    let connections = u64::try_from(connections).unwrap_or(u64::MAX);
    count(connections, "connection")
}

/// "a", "a and b", "a, b and c".
fn listed<T: AsRef<str>>(parts: &[T]) -> String {
    let parts: Vec<_> = parts.iter().map(AsRef::as_ref).collect();
    match &parts[..] {
        [] => String::new(),
        [only] => (*only).to_owned(),
        [first @ .., last] => format!("{} and {last}", first.join(", ")),
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    const DEVELOPMENT: Levels = Levels {
        read: Effect::Allow,
        change: Effect::Allow,
        high: Effect::Ask,
    };
    const STAGING: Levels = Levels {
        change: Effect::Ask,
        ..DEVELOPMENT
    };
    const PRODUCTION: Levels = Levels {
        read: Effect::Ask,
        change: Effect::Ask,
        high: Effect::Deny,
    };

    fn signed(team: &str, identifier: &str) -> AgentIdentity {
        AgentIdentity::Verified {
            team: team.to_owned(),
            identifier: identifier.to_owned(),
        }
    }

    fn unverified(script: Option<&str>) -> AgentIdentity {
        AgentIdentity::Unverified {
            path: PathBuf::from("/opt/homebrew/bin/node"),
            code_hash: vec![1],
            script: script.map(|path| ScriptIdentity {
                path: PathBuf::from(path),
                sha256: [1; 32],
            }),
        }
    }

    #[test]
    fn only_a_known_signature_gives_a_name_without_quotes() {
        let claude = signed("Q6L2SF6YDW", "com.anthropic.claude-code");
        let pretender = signed("EXAMPLE123", "com.anthropic.claude-code");
        for (identity, name, shown) in [
            (&claude, "2.1.9", "Claude Code"),
            (&pretender, "Claude Code", "“Claude Code”"),
            (&unverified(None), "Codex\n", "“Codex<U+000A>”"),
            (&unverified(Some("/srv/agent.js")), "node", "“agent.js”"),
            (
                &unverified(None),
                "Claude Code” (signed) “",
                "“Claude Code<U+201D> (signed) <U+201C>”",
            ),
            (&unverified(Some("/srv/a\".js")), "node", "“a<U+0022>.js”"),
        ] {
            assert_eq!(name_of((identity, name)), shown);
        }
    }

    #[test]
    fn a_name_that_a_program_chose_is_read_on_its_own() {
        let claude = signed("Q6L2SF6YDW", "com.anthropic.claude-code");
        let asks = |who: &str| format!("Let {who} in?");
        let signed = about((&claude, "2.1.9"), asks);
        assert_eq!(signed.shown, "Let Claude Code in?");
        assert_eq!((&signed.read, &signed.name), (&signed.shown, &None));

        let name = "x in? Checked by macOS. Let y";
        let chosen = about((&unverified(None), name), asks);
        assert_eq!(chosen.shown, format!("Let “{name}” in?"));
        assert_eq!(chosen.read, "Let this agent in?");
        assert!(chosen.name.unwrap().ends_with(&format!(": “{name}”")));
    }

    #[test]
    fn a_signature_names_whom_macos_checked() {
        let codex = signed("2DC432GLL2", "codex");
        assert_eq!(
            identity_in_full((&codex, Some("OpenAI"))),
            "Signed by OpenAI, checked by macOS"
        );
        assert_eq!(
            identity_in_short((&codex, None)),
            "Signed by team 2DC432GLL2"
        );
    }

    #[test]
    fn what_started_it_is_quoted_and_short() {
        let long = "Claude, signed by Anthropic PBC, checked by macOS".repeat(3);
        assert_eq!(in_quotes("Terminal"), "“Terminal”");
        assert!(in_quotes(&long).chars().count() < long.chars().count());
        assert_eq!(in_quotes("a”b"), "“a<U+201D>b”");
    }

    #[test]
    fn a_script_is_said_to_be_weaker() {
        let alone = reach_of(&unverified(None));
        assert_ne!(reach_of(&unverified(Some("/srv/agent.js"))), alone);
        assert_eq!(reach_of(&signed("EXAMPLE123", "a")), alone);
    }

    #[test]
    fn one_line_says_what_the_ticked_connections_allow() {
        let (dev, staging, prod) = (
            ("shop-dev", DEVELOPMENT),
            ("shop-staging", STAGING),
            ("shop-prod", PRODUCTION),
        );
        let nothing: &[(&str, Levels)] = &[];
        for (ticked, expected) in [
            (
                nothing,
                "It will see none until you tick one on the Agents page.",
            ),
            (
                &[dev],
                "Reading and changing data are allowed. High risk changes ask you first.",
            ),
            (
                &[staging],
                "Reading is allowed. Changing data and high risk changes ask you first.",
            ),
            (
                &[prod],
                "Reading and changing data ask you first. High risk changes are denied.",
            ),
            (
                &[dev, staging],
                "Reading is allowed. Changing data is allowed on shop-dev and asks you first on \
                 shop-staging. High risk changes ask you first.",
            ),
            (
                &[dev, ("activity-dev", DEVELOPMENT), prod],
                "Reading and changing data are allowed on 2 connections and ask you first on \
                 shop-prod. High risk changes ask you first on 2 connections and are denied on \
                 shop-prod.",
            ),
            (
                &[("shop", DEVELOPMENT), ("shop", PRODUCTION)],
                "Reading and changing data are allowed on 1 connection and ask you first on 1 \
                 connection. High risk changes ask you first on 1 connection and are denied on 1 \
                 connection.",
            ),
        ] {
            assert_eq!(allowed(ticked), expected);
        }
    }

    #[test]
    fn temporary_access_is_worded_as_what_it_allows() {
        let denied = Levels {
            read: Effect::Deny,
            ..PRODUCTION
        };
        for (up_to, levels, expected) in [
            (Risk::Change, STAGING, "May change data until 14:30"),
            (
                Risk::Change,
                PRODUCTION,
                "May read and change data until 14:30",
            ),
            (Risk::Change, denied, "May change data until 14:30"),
            (Risk::Read, PRODUCTION, "May read data until 14:30"),
        ] {
            assert_eq!(temporarily_allowed(((up_to, levels), "14:30")), expected);
        }
    }

    #[test]
    fn last_used_is_right_to_the_hour() {
        let now = OffsetDateTime::now_utc();
        for (ago, expected) in [
            (Duration::ZERO, "In the last hour"),
            (Duration::minutes(59), "In the last hour"),
            (Duration::hours(3), "3 h ago"),
            // The clock was set back.
            (-Duration::hours(3), "In the last hour"),
        ] {
            assert_eq!(last_used((now - ago, now)), expected);
        }
    }

    #[test]
    fn an_unverified_agent_lapses_sooner() {
        assert_eq!(lasts_for(&signed("EXAMPLE123", "a")), "90 days");
        assert_eq!(lasts_for(&unverified(None)), "30 days");
    }
}
