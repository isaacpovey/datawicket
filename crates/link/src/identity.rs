use std::{
    ffi::OsStr,
    io,
    iter::successors,
    path::{Path, PathBuf},
};

use datawicket_core::agent::{AgentIdentity, Caller};
use libc::pid_t;

use crate::{
    code::DeveloperId,
    error::IdentityError,
    platform::macos::{self, AuditToken, ProcessWatch, Signature},
    script::Interpreter,
};

/// The bridge's file name, and the identifier it must be signed with.
pub const BRIDGE_NAME: &str = "datawicket-mcp";
const MOST_SHELLS: usize = 8;
const MOST_ANCESTORS: usize = 32;

const FRIENDLY_NAMES: [(&str, &str, &str); 2] = [
    ("Q6L2SF6YDW", "com.anthropic.claude-code", "Claude Code"),
    ("2DC432GLL2", "codex", "Codex"),
];

/// How to tell our own bridge from any other program that connects.
#[derive(Debug, Clone)]
pub enum TrustedBridge {
    /// Signed with the Developer ID of this team.
    SignedBy { team: String },
    /// For development builds, which are not signed.
    AtPath(PathBuf),
}

impl TrustedBridge {
    fn is(&self, process: AuditToken) -> bool {
        match self {
            Self::SignedBy { team } => {
                let ours = DeveloperId {
                    team: team.clone(),
                    identifier: BRIDGE_NAME.to_owned(),
                };
                process.is_signed_by(&ours)
            }
            Self::AtPath(path) => match (path.canonicalize(), process.path()) {
                (Ok(expected), Ok(running)) => expected == running,
                _ => false,
            },
        }
    }
}

pub struct Agent {
    pub caller: Caller,
    pub watch: ProcessWatch,
}

pub struct Peer {
    pub process: AuditToken,
    pub trusted: TrustedBridge,
}

impl Peer {
    /// Blocks while macOS checks signatures and a script is read.
    pub fn identify(&self) -> Result<Agent, IdentityError> {
        if !self.trusted.is(self.process) {
            return Err(IdentityError::NotOurBridge);
        }
        let agent = find_agent(self.process)?;
        let watch = ProcessWatch::start(agent.pid()).or(Err(IdentityError::AgentGone))?;
        let caller = describe(agent)?;
        // `describe` checked the agent after the watch began, so no change goes unnoticed.
        if watch.has_ended() {
            return Err(IdentityError::ProcessChanged);
        }
        Ok(Agent { caller, watch })
    }
}

fn find_agent(bridge: AuditToken) -> Result<AuditToken, IdentityError> {
    let mut process = bridge;
    for _ in 0..=MOST_SHELLS {
        process = parent(process)?;
        if !process.is_apple_shell() {
            return Ok(process);
        }
    }
    Err(IdentityError::TooManyShells)
}

/// The program that started `child`, if it is still running. A process id alone would not do:
/// it can be reused, and a program can start the bridge and then turn into a trusted agent.
fn parent(child: AuditToken) -> Result<AuditToken, IdentityError> {
    let parent_id = macos::parent_id(child.pid()).or(Err(IdentityError::AgentGone))?;
    // This fails for `launchd`, which takes over programs whose parent has ended.
    let parent = AuditToken::of_process(parent_id).or(Err(IdentityError::AgentGone))?;
    let birth = macos::birth(child.pid()).or(Err(IdentityError::AgentGone))?;
    if birth.version != child.version() || birth.parent_version != parent.version() {
        return Err(IdentityError::ProcessChanged);
    }
    Ok(parent)
}

fn describe(agent: AuditToken) -> Result<Caller, IdentityError> {
    let program = Program::running_in(agent)?;
    let identity = match (&program.developer, program.interpreter()) {
        (Some(DeveloperId { team, identifier }), None) => AgentIdentity::Verified {
            team: team.clone(),
            identifier: identifier.clone(),
        },
        (None, None) if agent.is_part_of_macos() => return Err(IdentityError::SystemTool),
        (Some(_) | None, interpreter) => AgentIdentity::Unverified {
            path: program.path.clone(),
            code_hash: program.signature.code_hash.clone(),
            script: interpreter
                .map(|interpreter| interpreter.script_of(agent.pid()))
                .transpose()?,
        },
    };
    Ok(Caller {
        name: friendly_name(&identity).map_or_else(|| program.file_name(), str::to_owned),
        signer: program.organisation(),
        started_by: app_above(agent.pid()),
        path: program.path,
        identity,
    })
}

struct Program {
    path: PathBuf,
    signature: Signature,
    developer: Option<DeveloperId>,
}

impl Program {
    fn running_in(process: AuditToken) -> Result<Self, IdentityError> {
        let signature = process.signature().ok_or(IdentityError::InvalidSignature)?;
        Ok(Self {
            path: process.path()?,
            developer: process.developer(&signature),
            signature,
        })
    }

    /// A renamed interpreter still has its identifier, and an unsigned one still has its name.
    fn interpreter(&self) -> Option<&'static Interpreter> {
        Interpreter::named(&self.file_name())
            .or_else(|| Interpreter::named(&self.signature.identifier))
    }

    fn file_name(&self) -> String {
        self.path
            .file_name()
            .unwrap_or(self.path.as_os_str())
            .to_string_lossy()
            .into_owned()
    }

    /// Apple names every Developer ID certificate `Developer ID Application: <who> (<team>)`.
    fn organisation(&self) -> Option<String> {
        let team = &self.developer.as_ref()?.team;
        self.signature
            .certificate_name
            .as_deref()?
            .strip_prefix("Developer ID Application: ")?
            .strip_suffix(&format!(" ({team})"))
            .map(str::to_owned)
    }
}

fn friendly_name(identity: &AgentIdentity) -> Option<&'static str> {
    match identity {
        AgentIdentity::Verified { team, identifier } => FRIENDLY_NAMES
            .iter()
            .find(|(known_team, known, _)| known_team == team && known == identifier)
            .map(|(_, _, name)| *name),
        AgentIdentity::Unverified { .. } => None,
    }
}

/// Looks processes up by id alone, which is enough for something that is only shown.
fn app_above(agent: pid_t) -> Option<String> {
    successors(Some(agent), |process| macos::parent_id(*process).ok())
        .skip(1)
        .take(MOST_ANCESTORS)
        .find_map(|process| app_name(&macos::path_of_process(process).ok()?))
}

fn app_name(program: &Path) -> Option<String> {
    program
        .iter()
        .map(Path::new)
        .find(|part| part.extension() == Some(OsStr::new("app")))?
        .file_stem()
        .map(|name| name.to_string_lossy().into_owned())
}

/// The team that signed this program, if it has a Developer ID.
pub fn own_team() -> io::Result<Option<String>> {
    let own_id = pid_t::try_from(std::process::id()).map_err(io::Error::other)?;
    let app = AuditToken::of_process(own_id)?;
    Ok(app
        .signature()
        .and_then(|signature| app.developer(&signature))
        .map(|developer| developer.team))
}

#[cfg(test)]
mod tests {
    use std::{
        io::Write,
        process::{self, Command, Stdio},
    };

    use super::*;

    fn verified(team: &str, identifier: &str) -> AgentIdentity {
        AgentIdentity::Verified {
            team: team.to_owned(),
            identifier: identifier.to_owned(),
        }
    }

    #[test]
    fn a_friendly_name_needs_both_the_team_and_the_identifier() {
        for (identity, expected) in [
            (
                verified("Q6L2SF6YDW", "com.anthropic.claude-code"),
                Some("Claude Code"),
            ),
            (verified("2DC432GLL2", "codex"), Some("Codex")),
            (verified("2DC432GLL2", "com.anthropic.claude-code"), None),
            (verified("AAAAAAAAAA", "codex"), None),
            (verified("Q6L2SF6YDW", "codex"), None),
            (
                AgentIdentity::Unverified {
                    path: "/tmp/codex".into(),
                    code_hash: vec![1],
                    script: None,
                },
                None,
            ),
        ] {
            assert_eq!(friendly_name(&identity), expected, "{identity:?}");
        }
    }

    fn program(path: &str, identifier: &str) -> Program {
        Program {
            path: path.into(),
            signature: Signature {
                identifier: identifier.to_owned(),
                team: Some("2DC432GLL2".to_owned()),
                code_hash: vec![],
                certificate_name: Some(
                    "Developer ID Application: OpenAI OpCo, LLC (2DC432GLL2)".to_owned(),
                ),
            },
            developer: None,
        }
    }

    #[test]
    fn an_interpreter_is_recognised_after_being_renamed() {
        for (path, identifier, expected) in [
            ("/opt/node/bin/node", "a.out", true),
            ("/tmp/claude", "node", true),
            ("/tmp/claude", "com.anthropic.claude-code", false),
        ] {
            let interpreter = program(path, identifier).interpreter();
            assert_eq!(interpreter.is_some(), expected, "{path} {identifier}");
        }
    }

    #[test]
    fn a_signer_is_shown_only_after_macos_confirmed_it() {
        let claimed = program("/tmp/codex", "codex");
        assert_eq!(claimed.organisation(), None);
        let confirmed = Program {
            developer: Some(DeveloperId {
                team: "2DC432GLL2".to_owned(),
                identifier: "codex".to_owned(),
            }),
            ..claimed
        };
        assert_eq!(
            confirmed.organisation().as_deref(),
            Some("OpenAI OpCo, LLC")
        );
    }

    #[test]
    fn a_process_that_runs_another_program_is_not_the_same_one() {
        let mut shell = Command::new("/bin/bash")
            .args(["-c", "read; exec /bin/sleep 60"])
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        let current = |id: u32| AuditToken::of_process(id.try_into().unwrap());
        let before = current(shell.id()).unwrap();
        assert!(parent(before).unwrap() == current(process::id()).unwrap());

        shell.stdin.take().unwrap().write_all(b"\n").unwrap();
        while !current(shell.id()).is_ok_and(|now| now != before) {}
        assert!(matches!(parent(before), Err(IdentityError::ProcessChanged)));
        shell.kill().unwrap();
        shell.wait().unwrap();
    }

    #[test]
    fn the_app_is_the_outermost_one() {
        for (path, expected) in [
            (
                "/Applications/Code.app/Contents/Frameworks/Helper.app/Contents/MacOS/Helper",
                Some("Code"),
            ),
            ("/usr/bin/login", None),
        ] {
            assert_eq!(app_name(Path::new(path)).as_deref(), expected);
        }
    }
}
