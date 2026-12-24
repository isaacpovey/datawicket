use std::{sync::Arc, time::Duration};

use gpui::{App, AppContext, Context, EventEmitter, Task};

use super::{
    completion::Completion,
    known::Known,
    mongo::{Hint, HintRequest, Hints, find_hints},
};
use crate::console::SEARCHED_BYTES;

/// How long nobody types before the whole script is looked at.
const TYPING_RESTS: Duration = Duration::from_millis(500);

/// There are other [`Completion::hints`] now.
pub struct HintsChanged;

impl EventEmitter<HintsChanged> for Completion {}

/// What the editor says about names in the script.
#[derive(Default)]
pub struct Hinting {
    /// The cursor, until it moves away from what was typed.
    typed_at: Option<usize>,
    found: Arc<[Hint]>,
    /// Ends with the next edit, so what it finds always fits the text.
    _work: Option<Task<()>>,
}

impl Completion {
    /// In the order of the text.
    pub fn hints(&self) -> &Arc<[Hint]> {
        &self.hinting.found
    }

    pub(super) fn hint_after_typing_at(&mut self, cursor: usize, cx: &mut Context<Self>) {
        self.hinting.typed_at = Some(cursor);
        self.hint_anew(cx);
    }

    /// The name that was typed last is finished.
    pub(super) fn hint_about_typed(&mut self, cx: &Context<Self>) {
        if self.hinting.typed_at.take().is_some() {
            self.hint_soon(cx);
        }
    }

    /// What was found so far is for something else.
    pub(super) fn hint_anew(&mut self, cx: &mut Context<Self>) {
        self.set_hints(Arc::default(), cx);
        self.hint_soon(cx);
    }

    pub(super) fn hint_soon(&mut self, cx: &Context<Self>) {
        self.hinting._work = Some(cx.spawn(async move |completion, cx| {
            cx.background_executor().timer(TYPING_RESTS).await;
            let Ok(finding) = completion.update(cx, |it, cx| it.find_hints(cx)) else {
                // The tab was closed.
                return;
            };
            let hints = finding.await;
            completion
                .update(cx, |completion, cx| completion.take_hints(hints, cx))
                .unwrap_or(());
        }));
    }

    fn find_hints(&self, cx: &mut App) -> Task<Hints> {
        let text = self.editor.read(cx).text().clone();
        let known = self.known(cx);
        let Known::Script { catalog, samples } = known else {
            return Task::ready(Hints::default());
        };
        if text.len() > SEARCHED_BYTES {
            return Task::ready(Hints::default());
        }
        let (database, typed_at) = (self.database.clone(), self.hinting.typed_at);
        cx.background_spawn(async move {
            find_hints(HintRequest {
                text: &text.to_string(),
                typed_at,
                catalog: &catalog,
                samples: &samples,
                database: &database,
            })
        })
    }

    fn take_hints(&mut self, hints: Hints, cx: &mut Context<Self>) {
        let Hints { found, unsampled } = hints;
        self.set_hints(found.into(), cx);
        self.take_samples(unsampled, cx);
    }

    fn set_hints(&mut self, found: Arc<[Hint]>, cx: &mut Context<Self>) {
        if self.hinting.found != found {
            self.hinting.found = found;
            cx.emit(HintsChanged);
        }
    }
}
