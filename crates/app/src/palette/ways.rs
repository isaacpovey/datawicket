use datawicket_core::catalog::ObjectKind;

use super::{LookFor, OpenAs, Palette, Target};

/// One way to open a result, and what to call it.
pub struct Way {
    pub open_as: OpenAs,
    pub label: &'static str,
}

fn usual(label: &'static str) -> Way {
    Way {
        open_as: OpenAs::Usual,
        label,
    }
}

fn in_console() -> Way {
    Way {
        open_as: OpenAs::Console,
        label: "open in console",
    }
}

impl Palette {
    /// What the keys do to a result. The shell does it, in `shell/opening.rs`.
    pub(super) fn ways(&self, target: &Target) -> Vec<Way> {
        match (&self.look_for, target) {
            (LookFor::ConnectionFor(_), _) => vec![usual("open the query on it")],
            (LookFor::Everything { .. }, Target::Object(_, object))
                if object.kind == ObjectKind::Function =>
            {
                vec![usual("show source")]
            }
            (LookFor::Everything { .. }, Target::Object(_, _)) => {
                let structure = Way {
                    open_as: OpenAs::Structure,
                    label: "structure",
                };
                vec![usual("show in sidebar"), in_console(), structure]
            }
            (LookFor::Everything { .. }, Target::Connection(_)) => {
                vec![usual("open"), in_console()]
            }
            (LookFor::Everything { .. }, Target::Tab(_)) => vec![usual("go to tab")],
            (LookFor::Everything { .. }, Target::SavedQuery(_) | Target::Run(_)) => {
                vec![usual("open in a tab")]
            }
        }
    }
}
