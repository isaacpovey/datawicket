use datawicket_ui::{Button, ErrorState};
use gpui::{Context, Window};
use tokio_util::sync::CancellationToken;

use super::{
    Console,
    problem::Problem,
    work::{Start, Work, WorkKind},
};

impl Console {
    /// In the browser. Afterwards runs what was asked for, unless some of it had started.
    pub(super) fn sign_in_to_aws(
        &mut self,
        profile: String,
        (window, cx): (&mut Window, &mut Context<Self>),
    ) {
        let (offer, unstarted) = (self.problem.take(), self.unstarted.take());
        self.end_work(cx);
        self.unstarted = unstarted;
        let signing_in = (self.services.sign_in_to_aws)(profile.clone());
        let signing_in = self.services.bridge.run(signing_in);
        let cancel = CancellationToken::new();
        let cancelled = cancel.clone();
        let steps = cx.spawn_in(window, async move |console, cx| {
            let signed_in = cancelled.run_until_cancelled_owned(signing_in).await;
            let signed_in = signed_in.map(|signed_in| match signed_in {
                Ok(Ok(())) => Ok(()),
                Ok(Err(error)) => Err(Problem::not_signed_in((&profile, &error.to_string()))),
                Err(panic) => Err(Problem::not_signed_in((&profile, &panic.to_string()))),
            });
            // The tab may be closed by now.
            console
                .update_in(cx, |console, window, cx| {
                    console.end_sign_in((signed_in, offer), (window, cx));
                })
                .unwrap_or(());
        });
        let start = Start {
            kind: WorkKind::SignInToAws,
            cancel,
            steps,
        };
        self.work = Some(Work::start(start, cx));
        cx.notify();
    }

    fn end_sign_in(
        &mut self,
        (signed_in, offer): (Option<Result<(), Problem>>, Option<Problem>),
        (window, cx): (&mut Window, &mut Context<Self>),
    ) {
        // The browser can finish in the same moment as somebody cancels.
        let was_cancelled = self.work.take().is_some_and(|work| work.is_cancelling());
        cx.notify();
        match (signed_in.filter(|_| !was_cancelled), self.still_wanted()) {
            (Some(Ok(())), Some(asked)) => self.run_asked(asked, (window, cx)),
            (Some(Ok(())), None) => self.replace_offer(Problem::nothing_ran_again()),
            (Some(Err(problem)), _) => self.replace_offer(problem),
            (None, _) => self.problem = offer,
        }
    }

    /// The error of a script has a page of its own, below which another one would contradict it.
    fn replace_offer(&mut self, problem: Problem) {
        let failure = self.shown.as_mut().and_then(|it| it.failure.as_mut());
        match failure.filter(|it| it.expired_profile.is_some()) {
            Some(offer) => *offer = problem,
            None => self.problem = Some(problem),
        }
    }

    /// Offers nothing while the tab works, because taking the offer would end that work.
    pub(super) fn error_state(&self, problem: &Problem, cx: &Context<Self>) -> ErrorState {
        let state = ErrorState::new(problem.title.clone(), problem.message.clone());
        let state = state.severity(problem.severity);
        let (Some(profile), None) = (problem.expired_profile.clone(), &self.work) else {
            return state;
        };
        let sign_in = Button::new("Sign in to AWS");
        state.action(sign_in.on_click(cx.listener(move |console, _, window, cx| {
            console.sign_in_to_aws(profile.clone(), (window, cx));
        })))
    }
}
