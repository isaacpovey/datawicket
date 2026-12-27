//! Saves what was shown, and sorts out what could not be.

use std::rc::Rc;

use datawicket_core::{connection::Environment, engine::EngineError, value::Value};
use datawicket_runtime::ConnectionError;
use gpui::{Context, ParentElement, Styled, Task, div, px};
use gpui_component::{WindowExt, dialog::DialogId};
use tokio::sync::{mpsc, oneshot};

use super::{
    DataView, InWindow,
    ask::AskError,
    changes::{RowId, is_same},
    plan::{Edits, Plan},
    reading::in_words,
};
use crate::{console::count, read_route::ReadRoute};

/// Nothing else is changed until it ends.
pub struct Saving {
    pub stage: Stage,
    pub _work: Task<()>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    /// Whether to save on production. Nothing is sent yet.
    Asking(DialogId),
    Sent,
    /// Reads what somebody else made of a row.
    Comparing,
}

/// Only a successful replacement read from the writer settles a possible change.
pub enum AfterSave {
    CheckWriter,
    Saved { count: usize, keys: Vec<Key> },
}

type Key = Vec<(String, Value)>;

fn is_same_key(one: &Key, other: &Key) -> bool {
    let mut pairs = one.iter().zip(other);
    one.len() == other.len() && pairs.all(|(a, b)| a.0 == b.0 && is_same(&a.1, &b.1))
}

/// How many were saved before what went wrong, and what that was.
fn taken_apart(error: AskError) -> (usize, AskError) {
    match error {
        AskError::Connection(ConnectionError::Engine(EngineError::PartlySaved {
            saved,
            error,
        })) => (saved, (*error).into()),
        AskError::Connection(_) | AskError::Moved | AskError::NoAnswer => (0, error),
    }
}

fn conflicting(error: &AskError) -> Option<usize> {
    match error {
        AskError::Connection(ConnectionError::Engine(EngineError::EditConflict { edit })) => {
            Some(*edit)
        }
        AskError::Connection(_) | AskError::Moved | AskError::NoAnswer => None,
    }
}

/// Whether the server may have done it all the same.
fn is_uncertain(error: &AskError) -> bool {
    matches!(
        error,
        AskError::NoAnswer
            | AskError::Connection(ConnectionError::Engine(
                EngineError::Lost
                    | EngineError::StopUnconfirmed(_)
                    | EngineError::TimedOut(_)
                    | EngineError::Cancelled
            ))
    )
}

impl DataView {
    pub(super) fn save(&mut self, (window, cx): InWindow<'_, '_>) {
        if !self.has_unsaved() || !self.may_edit((window, cx)) {
            return;
        }
        match &self.planned.plan {
            Plan::Nothing => {}
            Plan::Asking { .. } => self.say("Look at what will be sent, and save again.", cx),
            Plan::Failed(_) => self.plan((window, cx)),
            Plan::Shown(edits) => {
                let edits = edits.clone();
                self.conflict = None;
                match self.connection.writer.environment {
                    Environment::Production => self.ask_before_saving(edits, (window, cx)),
                    Environment::Staging | Environment::Development => {
                        self.send(edits, (window, cx));
                    }
                }
            }
        }
    }

    fn ask_before_saving(&mut self, edits: Rc<Edits>, (window, cx): InWindow<'_, '_>) {
        let (dialog, mut agreed) = self.open_question(&edits.statements, (window, cx));
        let work = cx.spawn_in(window, async move |view, cx| {
            let answer = agreed.recv().await;
            // The tab may be closed by now, and that is no yes.
            view.update_in(cx, |view, window, cx| {
                view.finish_asking((edits, answer), (window, cx));
            })
            .unwrap_or(());
        });
        self.saving = Some(Saving {
            stage: Stage::Asking(dialog),
            _work: work,
        });
        cx.notify();
    }

    fn finish_asking(
        &mut self,
        (edits, yes): (Rc<Edits>, Option<()>),
        (window, cx): InWindow<'_, '_>,
    ) {
        self.saving = None;
        cx.notify();
        if yes.is_some() && self.may_edit((window, cx)) {
            self.send(edits, (window, cx));
        }
    }

    /// What was agreed to is not so any more.
    pub(super) fn drop_question(&mut self, (window, cx): InWindow<'_, '_>) {
        let is_asking = |saving: &mut Saving| matches!(saving.stage, Stage::Asking(_));
        if let Some(Saving {
            stage: Stage::Asking(dialog),
            ..
        }) = self.saving.take_if(is_asking)
        {
            window.close_dialog_by_id(dialog, cx);
        }
    }

    /// Goes on after the tab is closed, so that the answer is never in doubt because of that.
    fn send(&mut self, edits: Rc<Edits>, (window, cx): InWindow<'_, '_>) {
        let (answer, answered) = oneshot::channel();
        let saved = self.place().save(edits.edits.clone(), self.access);
        let services = &self.services;
        services.workers.start(&services.bridge, async move {
            // Nobody waits for it once the tab is closed.
            answer.send(saved.await).unwrap_or(());
        });
        let work = cx.spawn_in(window, async move |view, cx| {
            let result = answered.await.unwrap_or(Err(AskError::NoAnswer));
            // The tab may be closed by now.
            view.update_in(cx, |view, window, cx| {
                view.finish_saving((&edits.ids, result), (window, cx));
            })
            .unwrap_or(());
        });
        self.saving = Some(Saving {
            stage: Stage::Sent,
            _work: work,
        });
        cx.notify();
    }

    /// Gives one item for a yes, and ends without one for a no.
    fn open_question(
        &self,
        statements: &[String],
        (window, cx): InWindow<'_, '_>,
    ) -> (DialogId, mpsc::Receiver<()>) {
        let (agree, agreed) = mpsc::channel(1);
        let name = self.known(cx).map(|known| known.face.name.clone());
        let name = name.unwrap_or_default();
        let changes = self.words_for(statements.len());
        let shown: Vec<_> = statements
            .iter()
            .take(super::save_bar::ASKED_ABOUT)
            .collect();
        let hidden = statements.len() - shown.len();
        let lines: Vec<_> = shown
            .into_iter()
            .map(|it| crate::grid::one_line(it))
            .collect();
        let dialog = window.open_alert_dialog(cx, move |alert, _, _| {
            let agree = agree.clone();
            let lines = lines.iter().cloned().map(datawicket_ui::code_text);
            alert
                .title(format!("Save {changes} on {name}?"))
                .description(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(8.))
                        .child("This changes production for good:")
                        .children(lines)
                        .children((hidden > 0).then(|| format!("and {hidden} more"))),
                )
                .show_cancel(true)
                .ok_text("Save on production")
                .on_ok(move |_, _, _| {
                    // Full after the first yes, and closed once the tab is.
                    agree.try_send(()).unwrap_or(());
                    true
                })
        });
        (dialog, agreed)
    }

    pub(super) fn words_for(&self, changes: usize) -> String {
        count(u64::try_from(changes).unwrap_or(u64::MAX), "change")
    }

    fn finish_saving(
        &mut self,
        (ids, result): (&[RowId], Result<(), AskError>),
        (window, cx): InWindow<'_, '_>,
    ) {
        self.saving = None;
        self.estimate_again();
        cx.notify();
        let Err(error) = result else {
            return self.all_saved(ids, (window, cx));
        };
        let (saved, error) = taken_apart(error);
        let uncertain = is_uncertain(&error);
        let conflict = conflicting(&error).and_then(|edit| ids.get(edit));
        if saved > 0 || uncertain || conflict.is_some() {
            self.expect_refresh(AfterSave::CheckWriter);
        }
        let before = match saved {
            0 => String::new(),
            saved => {
                self.mark_saved(&ids[..saved.min(ids.len())], (window, cx));
                format!("{saved} of {} were saved. ", self.words_for(ids.len()))
            }
        };
        if let Some(id) = conflict {
            return self.look_at_conflict((*id, before), (window, cx));
        }
        let next = match uncertain {
            true => "Some may be saved all the same, so look before you save again.",
            false => "Correct it if you can, and save again.",
        };
        let words = in_words("The changes could not be saved", (&error, next));
        self.say(before + &words, cx);
    }

    fn mark_saved(&mut self, ids: &[RowId], (window, cx): InWindow<'_, '_>) {
        self.changes.mark_saved(ids.iter().copied());
        self.mark(cx);
        self.plan((window, cx));
    }

    fn expect_refresh(&mut self, outcome: AfterSave) {
        self.after_save = Some(outcome);
        if let Some(shown) = &mut self.shown {
            shown.reads = ReadRoute::Writer;
        }
    }

    fn all_saved(&mut self, ids: &[RowId], (window, cx): InWindow<'_, '_>) {
        self.expect_refresh(AfterSave::Saved {
            count: ids.len(),
            keys: self.keys_of(ids, cx),
        });
        self.mark_saved(ids, (window, cx));
        self.say(format!("Saved {}.", self.words_for(ids.len())), cx);
        self.read_shown_again((window, cx));
    }

    /// Of the rows that should still be there. The server makes the key of some new ones.
    fn keys_of(&self, ids: &[RowId], cx: &gpui::App) -> Vec<Key> {
        let now = self.changes.now();
        let rows = ids.iter().filter_map(|id| match id {
            RowId::New(position) => now.new.get(*position),
            RowId::Loaded(position) => now.touched.get(position)?.after.as_ref(),
        });
        let keys = self.with_rows(
            |from| {
                let keys = rows.map(|row| from.key_of(row));
                keys.filter(|key| key.len() == from.key.len()).collect()
            },
            cx,
        );
        keys.unwrap_or_default()
    }

    /// A row that no longer meets the filter, or is further down now, seems to have vanished.
    pub(super) fn after_reading_again(&mut self, cx: &mut Context<Self>) {
        let Some(AfterSave::Saved { count, keys }) = self.after_save.take() else {
            return;
        };
        let missing = self.with_rows(
            |from| {
                let sheet = self.shown.as_ref().map(|shown| &shown.sheet);
                let rows = sheet.into_iter().flat_map(|sheet| {
                    (0..sheet.len(cx)).filter_map(|position| sheet.values(position, cx))
                });
                let there: Vec<_> = rows.map(|row| from.key_of(row)).collect();
                let is_there = |key: &Key| there.iter().any(|other| is_same_key(key, other));
                keys.iter().filter(|key| !is_there(key)).count()
            },
            cx,
        );
        let saved = format!("Saved {}.", self.words_for(count));
        let thing = self.thing();
        let words = match missing.unwrap_or_default() {
            0 => saved,
            1 => format!("{saved} 1 {thing} is not among the {thing}s shown now."),
            missing => format!("{saved} {missing} {thing}s are not among those shown now."),
        };
        self.say(words, cx);
    }
}

#[cfg(test)]
mod tests {
    use datawicket_core::engine::Stop;

    use super::*;

    #[test]
    fn a_save_without_an_answer_may_have_been_done() {
        for (error, expected) in [
            (AskError::NoAnswer, true),
            (EngineError::Lost.into(), true),
            (EngineError::StopUnconfirmed(Stop::Cancelled).into(), true),
            (EngineError::Cancelled.into(), true),
            (AskError::Moved, false),
            (EngineError::EditConflict { edit: 0 }.into(), false),
            (EngineError::Unsupported(String::new()).into(), false),
        ] {
            assert_eq!(is_uncertain(&error), expected, "{error:?}");
        }
    }
}
