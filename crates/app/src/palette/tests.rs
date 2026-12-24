mod ranking;

use super::{Command, Palette, Shown};

impl Palette {
    /// The name of every row, with a star at the selected one.
    pub fn listed(&self) -> Vec<String> {
        let names: Vec<_> = match &self.shown {
            Shown::Nothing => vec![],
            Shown::Found(found) => found.iter().map(|it| it.label.name.as_ref()).collect(),
            Shown::Commands(found) => found.iter().map(|it| it.command.name.as_ref()).collect(),
        };
        let selected = self.cursor.position();
        names
            .into_iter()
            .enumerate()
            .map(|(position, name)| {
                let mark = if position == selected { "*" } else { "" };
                format!("{name}{mark}")
            })
            .collect()
    }

    pub fn commands(&self) -> &[Command] {
        &self.commands
    }
}
