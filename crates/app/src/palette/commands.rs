use std::ops::Range;

use gpui::{Action, App, FocusHandle, OwnedMenuItem, SharedString, Window};

use super::ranking::{AlsoIn, Candidate, Wanted, fit, folded, matched};
use crate::actions::{SearchOrJump, on_what_is_selected, shortcut_in};

/// Something the app can do now.
pub struct Command {
    pub name: SharedString,
    pub action: Box<dyn Action>,
    pub shortcut: Option<SharedString>,
}

impl Clone for Command {
    fn clone(&self) -> Self {
        Self {
            name: self.name.clone(),
            action: self.action.boxed_clone(),
            shortcut: self.shortcut.clone(),
        }
    }
}

pub struct FoundCommand {
    pub command: Command,
    /// The parts of the name that were typed.
    pub matched: Vec<Range<usize>>,
}

/// What acts on a selection and what is in the menu bar, as far as `keyboard` handles it.
pub fn available_in(keyboard: &FocusHandle, (window, cx): (&Window, &App)) -> Vec<Command> {
    let mut menus = cx.get_menus().unwrap_or_default().into_iter();
    // What is in the menu about the app itself is looked for least.
    let about_the_app = menus.next();
    let in_menus = menus.chain(about_the_app).flat_map(|menu| menu.items);
    on_what_is_selected()
        .into_iter()
        .chain(in_menus.filter_map(named))
        .filter(|(_, action)| {
            !action.partial_eq(&SearchOrJump)
                && window.is_action_available_in(action.as_ref(), keyboard, cx)
        })
        .map(|(name, action)| Command {
            name,
            shortcut: shortcut_in(keyboard, action.as_ref(), window).map(SharedString::from),
            action,
        })
        .collect()
}

fn named(item: OwnedMenuItem) -> Option<(SharedString, Box<dyn Action>)> {
    match item {
        OwnedMenuItem::Action { name, action, .. } => Some((name.into(), action)),
        OwnedMenuItem::Separator | OwnedMenuItem::Submenu(_) | OwnedMenuItem::SystemMenu(_) => None,
    }
}

/// Best first. All of them, in the order they came in, while no words are typed.
pub fn find(commands: &[Command], typed: &str) -> Vec<FoundCommand> {
    let typed = folded(typed);
    let wanted: Vec<_> = typed
        .split_whitespace()
        .map(|word| Wanted {
            word,
            also_in: AlsoIn::Nowhere,
        })
        .collect();
    let mut found: Vec<_> = commands
        .iter()
        .filter_map(|command| {
            let name = folded(&command.name);
            let candidate = Candidate {
                folded: &name,
                name: 0,
            };
            let fit = fit(&wanted, candidate);
            (wanted.is_empty() || fit.is_some()).then_some((fit, command))
        })
        .collect();
    found.sort_by_key(|(fit, _)| *fit);
    found
        .into_iter()
        .map(|(_, command)| FoundCommand {
            matched: matched(&wanted, &command.name),
            command: command.clone(),
        })
        .collect()
}
