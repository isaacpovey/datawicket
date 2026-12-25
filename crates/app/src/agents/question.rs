use std::{cell::Cell, rc::Rc};

use datawicket_core::operation::Risk;
use datawicket_runtime::ConsentId;
use gpui::{App, SharedString, Window};
use gpui_component::WindowExt;
use tokio::sync::oneshot;

use super::{
    change_access,
    guard::Guard,
    known::{AgentStore, NewLevel},
    page::save_level,
};
use crate::services::Services;

/// A level to open up, the name of its connection, and where to save it.
type Question = (NewLevel, SharedString, Services);

/// Before agents may change production without asking.
pub fn ask_first((new, connection, services): Question, (window, cx): (&mut Window, &mut App)) {
    let what = match new.risk {
        Risk::Read => "read data",
        Risk::Change => "change data",
        Risk::High => "change schemas, drop objects, and update or delete without a filter",
    };
    let guard = Rc::new(SheetsAbove::new((&services, cx)));
    window.open_alert_dialog(cx, move |alert, _, cx| {
        let (guard, services) = (Rc::clone(&guard), services.clone());
        guard.look((&services, cx));
        alert
            .title(format!(
                "Allow this on {connection}, a production database?"
            ))
            .description(format!(
                "Every agent that can see {connection} may then {what}, without asking you."
            ))
            .show_cancel(true)
            .ok_text("Allow")
            .on_ok(move |_, _, cx| {
                let is_meant = guard.lets_through((&services, cx));
                if is_meant {
                    save_level(new, (&services, cx));
                }
                is_meant
            })
    });
}

/// For a level that is shown as set. Asks when an earlier choice took it back, which the page may
/// not show yet.
pub fn ask_unless_set(question: Question, (window, cx): (&Window, &mut App)) {
    let (new, _, services) = question.clone();
    let (answer, is_set) = oneshot::channel();
    // Its turn comes after the earlier choices.
    let look = move |store: AgentStore| async move {
        // Fails only when the window is gone.
        answer.send(store.is_set(new).await?).unwrap_or(());
        Ok(())
    };
    change_access(look, (&services, cx));
    window
        .spawn(cx, async move |cx| {
            // Without an answer there was an error, which is shown already.
            if is_set.await == Ok(false) {
                let asked = cx.update(|window, cx| ask_first(question, (window, cx)));
                // The window may be gone.
                asked.unwrap_or(());
            }
        })
        .detach();
}

/// Guards a question that a connect sheet can open above, and close again, at any time. A key that
/// was meant for the sheet must not answer the question.
struct SheetsAbove(Cell<(Guard, Option<ConsentId>)>);

impl SheetsAbove {
    fn new((services, cx): (&Services, &App)) -> Self {
        let guard = Guard::new(cx.background_executor().now());
        Self(Cell::new((guard, sheet_in((services, cx)))))
    }

    /// Starts the wait again when another sheet is open than the last time, or none any more.
    fn look(&self, (services, cx): (&Services, &App)) {
        let above = sheet_in((services, cx));
        if self.0.get().1 != above {
            let guard = Guard::new(cx.background_executor().now());
            self.0.set((guard, above));
        }
    }

    fn lets_through(&self, (services, cx): (&Services, &App)) -> bool {
        self.look((services, cx));
        let (mut guard, above) = self.0.get();
        let lets_through = guard.lets_through(cx.background_executor().now());
        self.0.set((guard, above));
        lets_through
    }
}

/// The connect sheet that is open, in whichever window.
pub fn sheet_in((services, cx): (&Services, &App)) -> Option<ConsentId> {
    services.asking.read(cx).to_show().map(|it| it.id)
}
