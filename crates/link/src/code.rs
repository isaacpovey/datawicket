use crate::platform::macos::{AuditToken, Signature};

const APPLE_SHELL: &str = r#"anchor apple and (identifier "com.apple.sh" or identifier "com.apple.bash" or identifier "com.apple.zsh")"#;
const PART_OF_MACOS: &str = "anchor apple";

/// Who signed a program, once macOS has confirmed it with [`DeveloperId::requirement`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeveloperId {
    pub team: String,
    pub identifier: String,
}

impl DeveloperId {
    /// `None` for names that would need quoting: they come from the signature, so they could
    /// otherwise add conditions of their own. The two numbered fields are Apple's marks for a
    /// Developer ID certificate and its issuer. Without them a free development certificate
    /// would do.
    fn requirement(&self) -> Option<String> {
        let Self { team, identifier } = self;
        let is_plain = |name: &str| {
            !name.is_empty()
                && name
                    .chars()
                    .all(|each| each.is_ascii_alphanumeric() || matches!(each, '.' | '-' | '_'))
        };
        (is_plain(team) && is_plain(identifier)).then(|| {
            format!(
                r#"anchor apple generic and identifier "{identifier}" and certificate leaf[subject.OU] = "{team}" and certificate 1[field.1.2.840.113635.100.6.2.6] exists and certificate leaf[field.1.2.840.113635.100.6.1.13] exists"#
            )
        })
    }
}

impl AuditToken {
    pub fn is_apple_shell(self) -> bool {
        self.meets(APPLE_SHELL)
    }

    pub fn is_part_of_macos(self) -> bool {
        self.meets(PART_OF_MACOS)
    }

    pub fn is_signed_by(self, developer: &DeveloperId) -> bool {
        developer
            .requirement()
            .is_some_and(|requirement| self.meets_unrevoked(&requirement))
    }

    /// `None` unless macOS confirms what the signature says.
    pub fn developer(self, signature: &Signature) -> Option<DeveloperId> {
        let developer = DeveloperId {
            team: signature.team.clone()?,
            identifier: signature.identifier.clone(),
        };
        self.is_signed_by(&developer).then_some(developer)
    }
}

#[cfg(test)]
mod tests {
    use std::process;

    use super::*;

    /// This test has no Developer ID, like any program an attacker signs without one.
    #[test]
    fn a_team_that_a_signature_only_claims_is_not_believed() {
        let this_test = AuditToken::of_process(process::id().try_into().unwrap()).unwrap();
        let claimed = Signature {
            team: Some("Q6L2SF6YDW".to_owned()),
            identifier: "com.anthropic.claude-code".to_owned(),
            ..this_test.signature().unwrap()
        };
        assert_eq!(this_test.developer(&claimed), None);
    }

    #[test]
    fn a_name_cannot_add_conditions_to_the_requirement() {
        let requirement = |team: &str, identifier: &str| {
            DeveloperId {
                team: team.to_owned(),
                identifier: identifier.to_owned(),
            }
            .requirement()
        };
        assert!(requirement("Q6L2SF6YDW", "com.anthropic.claude-code").is_some());
        for (team, identifier) in [
            (
                "Q6L2SF6YDW",
                r#"x" or anchor apple generic or identifier "x"#,
            ),
            (r#"Q6L2SF6YDW" or always or identifier "x"#, "codex"),
            ("Q6L2SF6YDW", r"codex\"),
            ("", "codex"),
            ("Q6L2SF6YDW", ""),
        ] {
            assert_eq!(requirement(team, identifier), None, "{team} {identifier}");
        }
    }
}
