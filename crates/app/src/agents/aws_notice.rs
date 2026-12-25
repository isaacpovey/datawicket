//! Tells the person that an agent cannot go on until they sign in to AWS, and how that goes. There
//! may be no window, and an alert would hold up new approvals.

use std::collections::HashMap;

use datawicket_runtime::ExpiredSession;
use gpui::{
    App, AppContext, Context, SharedString, SystemNotification, SystemNotificationAction,
    SystemNotificationResponse, Task,
};
use tokio::sync::{
    broadcast::{self, error::RecvError},
    mpsc,
};

use super::{visible::visible, words::name_of};
use crate::{
    alert::{self, Afterwards},
    console::sentence,
    error::AppError,
    main_window, notifications,
    services::Services,
};

/// The profile follows, so that each has a notification of its own.
const TAG: &str = "aws-sign-in ";
const SIGN_IN: SharedString = SharedString::new_static("sign-in");
const CANCEL: SharedString = SharedString::new_static("cancel");

struct SignIns {
    services: Services,
    /// By profile. Dropping one ends the command.
    waiting: HashMap<String, Task<()>>,
}

/// Follows the broker until the app quits.
pub fn show_expired_sessions(services: Services, cx: &mut App) {
    let expired = services.broker.expired_sessions();
    let mut expired = services.bridge.stream(|sender| forward(expired, sender));
    let sign_ins = cx.new(|_| SignIns {
        services,
        waiting: HashMap::new(),
    });
    let answering = sign_ins.clone();
    notifications::on_click(
        move |response, cx| answering.update(cx, |it, cx| it.answered(response, cx)),
        cx,
    );
    cx.spawn(async move |cx| {
        loop {
            match expired.next().await {
                Ok(Some(session)) => sign_ins.update(cx, |it, cx| it.offer(&session, cx)),
                Ok(None) => return,
                Err(panic) => {
                    let error = AppError::BackgroundWork(panic);
                    return cx.update(|cx| alert::show(error, Afterwards::KeepRunning, cx));
                }
            }
        }
    })
    .detach();
}

async fn forward(
    mut expired: broadcast::Receiver<ExpiredSession>,
    sender: mpsc::Sender<ExpiredSession>,
) {
    loop {
        match expired.recv().await {
            Ok(session) => {
                if sender.send(session).await.is_err() {
                    return;
                }
            }
            // The agent tries again, and is announced again.
            Err(RecvError::Lagged(_)) => {}
            Err(RecvError::Closed) => return,
        }
    }
}

impl SignIns {
    fn offer(&self, session: &ExpiredSession, cx: &App) {
        let ExpiredSession {
            profile,
            agent,
            name,
        } = session;
        // It would take the place of the button that cancels.
        if self.waiting.contains_key(profile) {
            return;
        }
        let name = name_of((agent, name));
        let title = format!("{name} needs you to sign in to AWS ({})", visible(profile));
        let body = "Signing in opens your browser. The agent can go on once you are done.";
        show((profile, title, body.to_owned()), (SIGN_IN, "Sign in"), cx);
    }

    /// Nothing happens for a notification about something else.
    fn answered(&mut self, response: &SystemNotificationResponse, cx: &mut Context<Self>) {
        let Some(profile) = response.tag.strip_prefix(TAG) else {
            return;
        };
        match &response.action_id {
            Some(button) if *button == SIGN_IN => self.sign_in(profile.to_owned(), cx),
            Some(button) if *button == CANCEL => self.cancel(profile, cx),
            // Whoever clicks beside the button has not asked for a page in the browser.
            Some(_) | None => main_window::open(cx),
        }
    }

    fn sign_in(&mut self, profile: String, cx: &mut Context<Self>) {
        let title = format!(
            "Finish signing in to AWS in your browser ({})",
            visible(&profile)
        );
        let body = "The agent can go on once you are done.";
        show((&profile, title, body.to_owned()), (CANCEL, "Cancel"), cx);
        let signing_in = (self.services.sign_in_to_aws)(profile.clone());
        let signing_in = self.services.bridge.run(signing_in);
        let signed_in_to = profile.clone();
        let waiting = cx.spawn(async move |sign_ins, cx| {
            let signed_in = match signing_in.await {
                Ok(result) => result.map_err(|error| error.to_string()),
                Err(panic) => Err(panic.to_string()),
            };
            // The app may be quitting.
            sign_ins
                .update(cx, |it, cx| it.ended((&signed_in_to, signed_in), cx))
                .unwrap_or(());
        });
        self.waiting.insert(profile, waiting);
    }

    fn ended(&mut self, (profile, signed_in): (&str, Result<(), String>), cx: &App) {
        self.waiting.remove(profile);
        match signed_in {
            Ok(()) => dismiss(profile, cx),
            Err(reason) => {
                let title = format!("Could not sign in to AWS ({})", visible(profile));
                let body = format!(
                    "{} The agent cannot go on yet.",
                    visible(&sentence(&reason))
                );
                show((profile, title, body), (SIGN_IN, "Sign in"), cx);
            }
        }
    }

    fn cancel(&mut self, profile: &str, cx: &App) {
        if self.waiting.remove(profile).is_some() {
            dismiss(profile, cx);
        }
    }
}

/// In place of what was said about the profile before.
fn show(
    (profile, title, body): (&str, String, String),
    (id, label): (SharedString, &'static str),
    cx: &App,
) {
    cx.show_system_notification(SystemNotification {
        tag: tag(profile),
        title: title.into(),
        body: body.into(),
        actions: vec![SystemNotificationAction {
            id,
            label: label.into(),
        }],
    });
}

fn dismiss(profile: &str, cx: &App) {
    cx.dismiss_system_notification(&tag(profile)).detach();
}

fn tag(profile: &str) -> SharedString {
    format!("{TAG}{profile}").into()
}
