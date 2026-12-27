use std::{sync::Arc, time::Duration};

use datawicket_access::Levels;
use datawicket_core::connection::{Connection, Environment};
use datawicket_runtime::{ConsentAnswer, ConsentVerdict, PendingConsent};
use gpui::{App, AppContext, Context, Entity, FocusHandle, Focusable, Subscription, Task, Window};

use super::{
    guard::{Press, Presses},
    ticks::{Place, Tick, Ticks},
    words::allowed,
};
use crate::{
    console::sentence,
    error::AppError,
    services::{LastChange, Services},
};

/// Asks whether one program may use the databases.
pub struct ConnectSheet {
    pub(super) services: Services,
    pub(super) question: Arc<PendingConsent>,
    pub(super) ticks: Entity<Ticks>,
    /// As they were when they were ticked. One that leads somewhere else since then does not count.
    pub(super) ticked: Vec<Connection>,
    pub(super) presses: Presses,
    pub(super) stage: Stage,
    pub(super) paths: Paths,
    pub(super) focus: FocusHandle,
    _guard_is_over: Task<()>,
    _changes: [Subscription; 5],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Stage {
    Open,
    /// It goes away once the answer is saved, or is asked again.
    Answered,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Paths {
    Shortened,
    InFull,
}

impl ConnectSheet {
    pub fn new(
        (question, services): (Arc<PendingConsent>, Services),
        (window, cx): (&mut Window, &mut Context<Self>),
    ) -> Self {
        let known = services.known.clone();
        let is_harmless = |it: &&Connection| match it.environment {
            Environment::Development => true,
            Environment::Staging | Environment::Production => false,
        };
        let ticked = match services.asking.read(cx).ticked(question.id) {
            Some(ticked) => ticked.clone(),
            None => {
                let saved = known.read(cx).all().iter().map(|it| &it.saved);
                saved.filter(is_harmless).cloned().collect()
            }
        };
        let ticks = cx.new(|cx| Ticks::new((&known, Place::Question), cx));
        let changes = [
            cx.subscribe(&ticks, |sheet, _, tick, cx| sheet.tick(*tick, cx)),
            Self::hear_keys((window, cx)),
            cx.observe(&known, |sheet, _, cx| sheet.drop_changed(cx)),
            cx.observe(&services.agents, |_, _, cx| cx.notify()),
            // To the person it appears only now.
            cx.observe_window_activation(window, |sheet, window, cx| {
                if window.is_window_active() {
                    sheet.guard_again(cx);
                }
            }),
        ];
        let mut sheet = Self {
            // Nothing that the person changes elsewhere holds up the answer.
            services: Services {
                last_change: LastChange::default(),
                ..services
            },
            question,
            ticks,
            ticked,
            presses: Presses::new(cx.background_executor().now()),
            stage: Stage::Open,
            paths: Paths::Shortened,
            focus: cx.focus_handle(),
            _guard_is_over: Task::ready(()),
            _changes: changes,
        };
        sheet.drop_changed(cx);
        sheet.wait_for_guard(cx);
        sheet
    }

    /// Of all keys in its window, before any of them does something.
    fn hear_keys((window, cx): (&Window, &mut Context<Self>)) -> Subscription {
        let own = window.window_handle().window_id();
        let sheet = cx.weak_entity();
        cx.intercept_keystrokes(move |_, window, cx| {
            if window.window_handle().window_id() == own {
                // An error means that the sheet is gone.
                sheet.update(cx, Self::pressed).unwrap_or(());
            }
        })
    }

    pub(super) fn pressed(&mut self, cx: &mut Context<Self>) {
        match self.presses.press(cx.background_executor().now()) {
            Press::Early => {
                cx.stop_propagation();
                self.wait_for_guard(cx);
            }
            Press::Quick | Press::Refused | Press::Meant => {}
        }
    }

    fn guard_again(&mut self, cx: &mut Context<Self>) {
        self.presses = Presses::new(cx.background_executor().now());
        self.wait_for_guard(cx);
    }

    /// Then shows the buttons as available.
    fn wait_for_guard(&mut self, cx: &mut Context<Self>) {
        self._guard_is_over = cx.spawn(async move |sheet, cx| {
            // An error means that the sheet is gone.
            while let Ok(left) = sheet.update(cx, Self::guard_left)
                && !left.is_zero()
            {
                cx.background_executor().timer(left).await;
            }
        });
        cx.notify();
    }

    fn guard_left(&mut self, cx: &mut Context<Self>) -> Duration {
        let left = self.presses.left(cx.background_executor().now());
        if left.is_zero() {
            cx.notify();
        }
        left
    }

    fn takes_answer(&mut self, cx: &mut Context<Self>) -> bool {
        let takes_it = self.stage == Stage::Open && self.presses.answers();
        if !takes_it {
            self.wait_for_guard(cx);
        }
        takes_it
    }

    fn tick(&mut self, Tick(connection): Tick, cx: &mut Context<Self>) {
        if self.stage == Stage::Answered {
            return;
        }
        let before = self.ticked.len();
        self.ticked.retain(|it| it.id != connection);
        if self.ticked.len() == before {
            let known = self.services.known.read(cx).find(connection);
            self.ticked.extend(known.map(|known| known.saved.clone()));
        }
        self.show_ticks(cx);
    }

    fn drop_changed(&mut self, cx: &mut Context<Self>) {
        let known = self.services.known.read(cx);
        self.ticked.retain(|ticked| {
            let now = known.find(ticked.id);
            now.is_some_and(|now| now.saved.is_same_apart_from_its_place(ticked))
        });
        self.show_ticks(cx);
    }

    fn show_ticks(&self, cx: &mut Context<Self>) {
        let ticked = self.ticked.iter().map(|it| it.id).collect();
        self.ticks.update(cx, |ticks, cx| ticks.show(ticked, cx));
        let (question, ticked) = (self.question.id, self.ticked.clone());
        let asking = &self.services.asking;
        asking.update(cx, |asking, _| asking.keep_ticked(question, ticked));
        cx.notify();
    }

    pub(super) fn allow(&mut self, cx: &mut Context<Self>) {
        // The person has to have read what it means.
        if self.meaning(cx).is_ok() {
            let connections = self.ticked.clone();
            self.answer(ConsentVerdict::Connect { connections }, cx);
        }
    }

    pub(super) fn answer(&mut self, verdict: ConsentVerdict, cx: &mut Context<Self>) {
        if !self.takes_answer(cx) {
            return;
        }
        self.stage = Stage::Answered;
        let broker = self.services.broker.clone();
        let answer = ConsentAnswer {
            consent: self.question.id,
            verdict,
        };
        let work = async move {
            let answered = broker.decide_consent(answer).await;
            answered.map_err(AppError::AgentNotAnswered)
        };
        let sheet = cx.weak_entity();
        let ask_again = move |cx: &mut App| {
            let asked = sheet.update(cx, |sheet, cx| {
                sheet.stage = Stage::Open;
                sheet.guard_again(cx);
            });
            // It is gone, unless a connection was not what it was when the person saw it.
            asked.unwrap_or(());
        };
        self.services.change_or((work, ask_again), cx);
        cx.notify();
    }

    pub(super) fn put_aside(&mut self, cx: &mut Context<Self>) {
        if self.takes_answer(cx) {
            let question = self.question.id;
            let asking = &self.services.asking;
            asking.update(cx, |asking, cx| asking.put_aside(question, cx));
        }
    }

    /// What the levels mean for what is ticked, or why that is not known.
    pub(super) fn meaning(&self, cx: &App) -> Result<String, String> {
        let saved = self.services.agents.read(cx).read().map_err(|error| {
            let error = sentence(&error.to_string());
            format!("What agents may do could not be read, so nobody can be let in. {error}")
        })?;
        let levels = self.ticked.iter().map(|it| {
            let levels = saved.levels_of(it.id)?;
            Some((it.name.as_str(), levels.that_apply().on(it)))
        });
        let levels: Option<Vec<(&str, Levels)>> = levels.collect();
        let levels = levels.ok_or("Reading what agents may do…")?;
        Ok(allowed(&levels))
    }
}

impl Focusable for ConnectSheet {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}
