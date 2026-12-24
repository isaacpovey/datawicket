use datawicket_core::{connection::ConnectionId, engine::Language};
use gpui::App;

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

impl Palette {
    /// What the keys do to a result. The shell does it, in `shell/opening.rs`.
    pub(super) fn ways(&self, target: &Target, cx: &App) -> Vec<Way> {
        match (&self.look_for, target) {
            (LookFor::ConnectionFor(_), _) => vec![usual("open the query on it")],
            (LookFor::Everything { .. }, Target::Object(connection, _)) => {
                self.with_console(usual("show in sidebar"), (*connection, cx))
            }
            (LookFor::Everything { .. }, Target::Connection(connection)) => {
                self.with_console(usual("open"), (*connection, cx))
            }
            (LookFor::Everything { .. }, Target::Tab(_)) => vec![usual("go to tab")],
            (LookFor::Everything { .. }, Target::SavedQuery(_) | Target::Run(_)) => {
                vec![usual("open in a tab")]
            }
        }
    }

    fn with_console(&self, first: Way, (connection, cx): (ConnectionId, &App)) -> Vec<Way> {
        let known = self.services.known.read(cx);
        let console = known
            .using(Language::Sql)
            .any(|it| it.id == connection)
            .then_some(Way {
                open_as: OpenAs::Console,
                label: "open in console",
            });
        [first].into_iter().chain(console).collect()
    }
}
