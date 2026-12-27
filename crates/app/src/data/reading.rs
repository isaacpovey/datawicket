//! Brings rows in: the first ones, more of them, or the same ones again.

use std::{num::NonZeroU32, time::Instant};

use datawicket_core::browse::PageKey;
use gpui::{AsyncWindowContext, Context, Focusable, Task, WeakEntity, Window};
use gpui_component::WindowExt;

use super::{
    DataView, Described, InWindow, Shown, Whereabouts,
    ask::{AskError, Asked, Fetched, PAGE_ROWS, Question},
    paging::{Next, Total},
    sheet::Sheet,
};
use crate::{
    console::SHOWN_AFTER,
    grid::GridEvent,
    read_route::ReadRoute,
    structure::{Remedy, SigningIn, Trouble},
    tree::TreeEvent,
};

/// Reading as many as there were can take a while, so it stops here.
const MOST_AT_ONCE: usize = 2_000;

#[derive(Debug, Clone, PartialEq)]
pub enum Reach {
    Start,
    More(PageKey),
    /// As many as there are now, and what is on screen stays there.
    Again(ReadRoute),
}

/// Replacing it drops an older answer that is still on its way.
pub struct Reading {
    pub reach: Reach,
    started: Instant,
    _work: Task<()>,
    _shown_later: Task<()>,
}

impl Reading {
    /// Something that ends sooner would only flicker.
    pub fn is_visible(&self) -> bool {
        self.started.elapsed() >= SHOWN_AFTER
    }

    pub fn brings_other_rows(&self) -> bool {
        match self.reach {
            Reach::Start | Reach::Again(_) => true,
            Reach::More(_) => false,
        }
    }
}

pub fn trouble(title: &'static str, error: &AskError) -> Trouble {
    match error {
        AskError::Connection(error) => Trouble::of(title, error),
        AskError::Moved => Trouble::connection_changed(),
        AskError::NoAnswer => Trouble::failed(title, &error.to_string()),
    }
}

/// Where there is no room for a button, so that `next` says what to do.
pub fn in_words(title: &'static str, (error, next): (&AskError, &str)) -> String {
    let trouble = trouble(title, error);
    format!("{}. {} {next}", trouble.title, trouble.message)
}

impl DataView {
    pub(super) fn read(
        &mut self,
        (question, reach): (Question, Reach),
        (window, cx): InWindow<'_, '_>,
    ) {
        if self.whereabouts == Whereabouts::Moved {
            return;
        }
        let loaded = self.shown.as_ref().map_or(0, |it| self.loaded(it, cx));
        let (after, rows, held) = match &reach {
            Reach::Start => (None, PAGE_ROWS, 0),
            Reach::More(key) => {
                let held = self.shown.as_ref().map_or(0, |shown| shown.held);
                (Some(key.clone()), PAGE_ROWS, held)
            }
            Reach::Again(_) => {
                let rows = u32::try_from(loaded.min(MOST_AT_ONCE)).ok();
                let rows = rows.and_then(NonZeroU32::new).unwrap_or(PAGE_ROWS);
                (None, rows.max(PAGE_ROWS), 0)
            }
        };
        let asked = Asked {
            question: question.clone(),
            after,
            rows,
            held,
        };
        let page = self
            .services
            .bridge
            .run(self.place_on(self.route_for(&reach)).page(asked));
        let work = cx.spawn_in(window, async move |view, cx| {
            let page = page.await.unwrap_or(Err(AskError::NoAnswer));
            finish(&view, page, cx);
        });
        self.wanted = question;
        self.reading = Some(Reading {
            reach,
            started: Instant::now(),
            _work: work,
            _shown_later: cx.spawn(async move |view, cx| {
                cx.background_executor().timer(SHOWN_AFTER).await;
                view.update(cx, |_, cx| cx.notify()).unwrap_or(());
            }),
        });
        cx.notify();
    }

    fn route_for(&self, reach: &Reach) -> ReadRoute {
        match reach {
            Reach::More(_) => self.shown.as_ref().map_or(self.reads, |it| it.reads),
            // A failed refresh leaves the save notice pending until a writer read succeeds.
            Reach::Start | Reach::Again(_) if self.just_saved.is_some() => ReadRoute::Writer,
            Reach::Start => self.reads,
            Reach::Again(reads) => *reads,
        }
    }

    /// What is on screen, as it is now. That is not what was asked last when that failed.
    pub(super) fn read_shown_again(&mut self, (window, cx): InWindow<'_, '_>) {
        if let Some(shown) = &self.shown {
            self.read(
                (shown.question.clone(), Reach::Again(ReadRoute::Writer)),
                (window, cx),
            );
        }
    }

    /// How many of the rows on screen the server gave.
    pub(super) fn loaded(&self, shown: &Shown, cx: &gpui::App) -> usize {
        shown.sheet.len(cx) - self.changes.now().new.len()
    }

    fn finish_reading(&mut self, page: Result<Fetched, AskError>, (window, cx): InWindow<'_, '_>) {
        let Some(Reading { reach, .. }) = self.reading.take() else {
            return;
        };
        cx.notify();
        let fetched = match page {
            Ok(fetched) => fetched,
            Err(error) => {
                let title = match self.shown {
                    Some(_) => "This could not be read. The rows below are from before",
                    None => "The rows could not be read",
                };
                self.trouble = Some(trouble(title, &error));
                return;
            }
        };
        self.trouble = None;
        match reach {
            Reach::More(_) => self.add_rows(fetched, cx),
            Reach::Start | Reach::Again(_) => {
                self.show((fetched, &reach), (window, cx));
                self.after_reading_again(cx);
            }
        }
    }

    fn add_rows(&mut self, fetched: Fetched, cx: &mut Context<Self>) {
        if let Some(shown) = &mut self.shown {
            shown.next = fetched.next;
            shown.held = fetched.held;
            shown.sheet.clone().push(fetched.rows, cx);
        }
    }

    fn show(&mut self, (fetched, reach): (Fetched, &Reach), (window, cx): InWindow<'_, '_>) {
        let question = self.wanted.clone();
        let reads = self.route_for(reach);
        let count = self.count_of(&fetched, (&question, reach, reads));
        let Fetched {
            columns,
            rows,
            next,
            held,
            order_at_first,
        } = fetched;
        let stays = matches!(reach, Reach::Again(_));
        let selected = stays.then(|| self.selected_among(&rows, cx)).flatten();
        self.forget_places(cx);
        let fits = |shown: &Shown| shown.sheet.columns(cx) == columns.as_deref();
        match self.shown.as_mut().filter(|shown| fits(shown)) {
            Some(shown) => {
                (shown.question, shown.next, shown.held) = (question, next, held);
                (shown.total, shown.counting) = count;
                shown.reads = reads;
                shown.order_at_first = order_at_first;
                shown.sheet.clone().replace((rows, selected), cx);
                if *reach == Reach::Start {
                    shown.sheet.clone().go_to_top(cx);
                }
            }
            None => {
                let had_keyboard = self.focus_handle(cx).contains_focused(window, cx);
                let sheet = Sheet::new((columns, rows), (window, cx));
                sheet.add_to_menu(super::looking::menu(cx.weak_entity()), cx);
                self.shown = Some(Shown {
                    reads,
                    question,
                    order_at_first,
                    next,
                    total: count.0,
                    counting: count.1,
                    held,
                    _events: follow(&sheet, (window, cx)),
                    sheet,
                });
                if had_keyboard {
                    self.focus_handle(cx).focus(window, cx);
                }
            }
        }
        self.mark(cx);
    }

    /// In another order there are as many as before.
    fn count_of(
        &mut self,
        fetched: &Fetched,
        (question, reach, reads): (&Question, &Reach, ReadRoute),
    ) -> (Total, Option<Task<()>>) {
        if fetched.next == Next::End {
            let rows = u64::try_from(fetched.rows.len()).unwrap_or(u64::MAX);
            return (Total::Exactly(rows), None);
        }
        let shown = self.shown.as_mut().filter(|shown| {
            *reach == Reach::Start
                && shown.reads == reads
                && shown.question.filter == question.filter
        });
        match shown {
            Some(shown) => (shown.total, shown.counting.take()),
            None => (self.estimate(question), None),
        }
    }

    /// Not while something else is read, and not after a failure, which would repeat for ever.
    pub(super) fn read_more(&mut self, (window, cx): InWindow<'_, '_>) {
        if self.reading.is_some() || self.trouble.is_some() || self.saving.is_some() {
            return;
        }
        let Some(shown) = &self.shown else {
            return;
        };
        if let Next::After(key) = &shown.next {
            let more = (shown.question.clone(), Reach::More(key.clone()));
            self.read(more, (window, cx));
        }
    }

    pub(super) fn refresh(&mut self, (window, cx): InWindow<'_, '_>) {
        self.unless_unsaved(
            |view, window, cx| {
                view.estimate_again();
                view.describe(cx);
                let reach = match &view.shown {
                    Some(shown) if shown.question == view.wanted => Reach::Again(view.reads),
                    Some(_) | None => Reach::Start,
                };
                view.read((view.wanted.clone(), reach), (window, cx));
            },
            (window, cx),
        );
    }

    /// Does it at once, or only after somebody agreed to lose what is not saved.
    pub(super) fn unless_unsaved(
        &mut self,
        then: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
        (window, cx): InWindow<'_, '_>,
    ) {
        self.notice = None;
        if self.saving.is_some() {
            return self.say("The changes are being saved. Try again in a moment.", cx);
        }
        if !self.has_unsaved() {
            return then(self, window, cx);
        }
        let then = std::rc::Rc::new(then);
        let view = cx.entity();
        let lost = self.what_is_unsaved();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let (view, then) = (view.clone(), then.clone());
            alert
                .title("Discard your changes?")
                .description(lost.clone())
                .show_cancel(true)
                .ok_text("Discard")
                .on_ok(move |_, window, cx| {
                    view.update(cx, |view, cx| view.agree_to_lose(&*then, (window, cx)));
                    true
                })
        });
    }

    fn agree_to_lose(
        &mut self,
        then: &dyn Fn(&mut Self, &mut Window, &mut Context<Self>),
        (window, cx): InWindow<'_, '_>,
    ) {
        // A save may have started while the question was open.
        if self.saving.is_none() {
            self.discard((window, cx));
            then(self, window, cx);
        }
    }

    pub(super) fn put_right(&mut self, remedy: &Remedy, (window, cx): InWindow<'_, '_>) {
        match remedy {
            Remedy::Reconnect => self.unless_unsaved(Self::reconnect, (window, cx)),
            Remedy::LoadAgain | Remedy::CopyAgain => self.try_again((window, cx)),
            Remedy::SignInToAws(profile) => self.sign_in_to_aws(profile, (window, cx)),
            Remedy::CancelSignIn => self.cancel_sign_in(cx),
        }
    }

    /// What failed before. Rows that are there stay when it was only about more of them.
    fn try_again(&mut self, (window, cx): InWindow<'_, '_>) {
        self.trouble = None;
        let is_shown = |shown: &Shown| shown.question == self.wanted;
        match self.shown.as_ref().is_some_and(is_shown) {
            true => match self.has_unsaved() {
                true => self.read_more((window, cx)),
                false => self.read(
                    (self.wanted.clone(), Reach::Again(self.reads)),
                    (window, cx),
                ),
            },
            false => self.unless_unsaved(
                |view, window, cx| view.read((view.wanted.clone(), Reach::Start), (window, cx)),
                (window, cx),
            ),
        }
    }

    /// Follows the connection to where it leads now.
    fn reconnect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(known) = self.known(cx) else {
            return;
        };
        let (saved, access) = (
            self.services.known.read(cx).tree.settings(&known.saved),
            crate::console::Access::for_grid(&known.saved),
        );
        if self.whereabouts == Whereabouts::Moved {
            self.forget_places(cx);
            (self.connection, self.access) = (saved, access);
            self.whereabouts = Whereabouts::Here;
            self.suggest_columns(cx);
            self.shown = None;
            self.described = Described::NotKnown;
        }
        self.trouble = None;
        self.describe(cx);
        self.read((self.wanted.clone(), Reach::Start), (window, cx));
    }

    /// In the browser. Asks the server again afterwards.
    fn sign_in_to_aws(&mut self, profile: &str, (window, cx): InWindow<'_, '_>) {
        let signing_in = (self.services.sign_in_to_aws)(profile.to_owned());
        let signing_in = self.services.bridge.run(signing_in);
        let work = cx.spawn_in(window, async move |view, cx| {
            let signed_in = match signing_in.await {
                Ok(result) => result.map_err(|error| error.to_string()),
                Err(panic) => Err(panic.to_string()),
            };
            // The tab may be closed by now.
            view.update_in(cx, |view, window, cx| {
                view.finish_signing_in(signed_in, (window, cx));
            })
            .unwrap_or(());
        });
        self.signing_in = Some(SigningIn::new(profile, work));
        cx.notify();
    }

    pub(super) fn cancel_sign_in(&mut self, cx: &mut Context<Self>) {
        self.signing_in = None;
        cx.notify();
    }

    pub(super) fn finish_signing_in(
        &mut self,
        signed_in: Result<(), String>,
        (window, cx): InWindow<'_, '_>,
    ) {
        self.signing_in = None;
        cx.notify();
        match signed_in {
            Ok(()) => self.try_again((window, cx)),
            Err(reason) => {
                // Their answers would only say again that the session has expired.
                (self.reading, self.asking) = (None, None);
                self.trouble = Some(Trouble::failed("Could not sign in to AWS", &reason));
            }
        }
    }
}

fn finish(
    view: &WeakEntity<DataView>,
    page: Result<Fetched, AskError>,
    cx: &mut AsyncWindowContext,
) {
    // The tab may be closed by now.
    view.update_in(cx, |view, window, cx| {
        view.finish_reading(page, (window, cx))
    })
    .unwrap_or(());
}

fn follow(sheet: &Sheet, (window, cx): InWindow<'_, '_>) -> gpui::Subscription {
    match sheet {
        Sheet::Rows(grid) => {
            cx.subscribe_in(grid, window, |view, _, event, window, cx| match event {
                GridEvent::NearEnd => view.read_more((window, cx)),
                GridEvent::SortBy(column) => view.sort_by_column(*column, (window, cx)),
                GridEvent::Follow(_) => view.open_linked(cx),
                GridEvent::Edit => view.edit_selected((window, cx)),
            })
        }
        Sheet::Documents(tree) => {
            cx.subscribe_in(tree, window, |view, _, event, window, cx| match event {
                TreeEvent::NearEnd => view.read_more((window, cx)),
                TreeEvent::Edit => view.edit_selected((window, cx)),
            })
        }
    }
}
