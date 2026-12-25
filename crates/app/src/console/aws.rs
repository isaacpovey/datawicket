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
        let signing_in = (self.services.sign_in_to_aws)(profile);
        let signing_in = self.services.bridge.run(signing_in);
        let cancel = CancellationToken::new();
        let cancelled = cancel.clone();
        let steps = cx.spawn_in(window, async move |console, cx| {
            let ended = match cancelled.run_until_cancelled_owned(signing_in).await {
                None => Err(offer),
                Some(Ok(Ok(()))) => Ok(()),
                Some(Ok(Err(error))) => Err(Some(Problem::not_signed_in(&error.to_string()))),
                Some(Err(panic)) => Err(Some(Problem::not_signed_in(&panic.to_string()))),
            };
            // The tab may be closed by now.
            console
                .update_in(cx, |console, window, cx| {
                    console.end_sign_in(ended, (window, cx));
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
        ended: Result<(), Option<Problem>>,
        (window, cx): (&mut Window, &mut Context<Self>),
    ) {
        self.work = None;
        cx.notify();
        match (ended, self.unstarted.clone()) {
            (Ok(()), Some(asked)) => self.run_asked(asked, (window, cx)),
            (Ok(()), None) => {}
            (Err(problem), _) => self.problem = problem,
        }
    }
}

pub(super) fn error_state(problem: &Problem, cx: &Context<Console>) -> ErrorState {
    let state = ErrorState::new(problem.title.clone(), problem.message.clone());
    let state = state.severity(problem.severity);
    let Some(profile) = problem.expired_profile.clone() else {
        return state;
    };
    let sign_in = Button::new("Sign in to AWS");
    state.action(sign_in.on_click(cx.listener(move |console, _, window, cx| {
        console.sign_in_to_aws(profile.clone(), (window, cx));
    })))
}
