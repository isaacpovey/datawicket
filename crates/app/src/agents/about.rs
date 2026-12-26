//! Sentences with the name of an agent in them.

use datawicket_core::agent::AgentIdentity;
use datawicket_ui::{read_as, title};
use gpui::{Div, ParentElement, Styled, div};

use super::words::{chose_its_name, name_of};
use crate::console::sentence;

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
    pub fn heading(self) -> Div {
        div()
            .relative()
            // First, because the sentence can hold names of others.
            .children(self.name.map(|name| {
                // Without a size, a screen reader could pass over it.
                read_as(("agent", name), div().absolute().size_full())
            }))
            .child(read_as(("who asks", self.read), title(self.shown)))
    }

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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_world::programs::unverified;

    #[test]
    fn a_name_that_a_program_chose_is_read_on_its_own() {
        let claude = AgentIdentity::Verified {
            team: "Q6L2SF6YDW".to_owned(),
            identifier: "com.anthropic.claude-code".to_owned(),
        };
        let asks = |who: &str| format!("Let {who} in?");
        let signed = about((&claude, "2.1.9"), asks);
        assert_eq!(signed.shown, "Let Claude Code in?");
        assert_eq!((&signed.read, &signed.name), (&signed.shown, &None));

        let name = "x in? Checked by macOS. Let y";
        let chosen = about((&unverified("helper").identity, name), asks);
        assert_eq!(chosen.shown, format!("Let “{name}” in?"));
        assert_eq!(chosen.read, "Let this agent in?");
        assert!(chosen.name.unwrap().ends_with(&format!(": “{name}”")));
    }
}
