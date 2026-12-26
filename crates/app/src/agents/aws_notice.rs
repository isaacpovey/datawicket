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

/// A number follows.
const TAG: &str = "aws-sign-in ";
/// macOS keeps every other set of buttons for good, so there are only these.
const SIGN_IN: Button = Button {
    id: "sign-in",
    label: "Sign in",
};
const CANCEL: Button = Button {
    id: "cancel",
    label: "Cancel",
};

struct SignIns {
    services: Services,
    /// By profile.
    notices: HashMap<String, Notice>,
    shown: u64,
}

/// The notification that is there for a profile.
struct Notice {
    /// No other notification has the same, so a late click on one that was replaced does nothing.
    tag: SharedString,
    stage: Stage,
}

enum Stage {
    Offered {
        /// Why it failed the last time.
        failure: Option<String>,
    },
    /// Dropping it ends the command.
    Waiting(#[expect(dead_code, reason = "it is only held")] Task<()>),
}

struct Words {
    title: String,
    body: String,
    button: Button,
}

struct Button {
    id: &'static str,
    label: &'static str,
}

/// Follows the broker until the app quits.
pub fn show_expired_sessions(services: Services, cx: &mut App) {
    let expired = services.broker.expired_sessions();
    let mut expired = services.bridge.stream(|sender| forward(expired, sender));
    let sign_ins = cx.new(|_| SignIns {
        services,
        notices: HashMap::new(),
        shown: 0,
    });
    let quitting = sign_ins.clone();
    // macOS would keep them, and their buttons would do nothing any more.
    cx.on_app_quit(move |cx| {
        let notices = quitting.update(cx, |it, _| std::mem::take(&mut it.notices));
        let going = notices.into_values();
        let going: Vec<_> = going
            .map(|notice| cx.dismiss_system_notification(&notice.tag))
            .collect();
        async {
            for gone in going {
                gone.await;
            }
        }
    })
    .detach();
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
    fn offer(&mut self, session: &ExpiredSession, cx: &App) {
        let ExpiredSession {
            profile,
            agent,
            name,
        } = session;
        let failure = match self.notices.get(profile).map(|it| &it.stage) {
            // It would take the place of the button that cancels.
            Some(Stage::Waiting(_)) => return,
            Some(Stage::Offered { failure }) => failure.clone(),
            None => None,
        };
        let name = name_of((agent, name));
        let next = "Signing in opens your browser. The agent can go on once you are done.";
        let words = Words {
            title: format!("{name} needs you to sign in to AWS ({})", visible(profile)),
            body: match &failure {
                Some(reason) => format!("The last time it failed: {reason} {next}"),
                None => next.to_owned(),
            },
            button: SIGN_IN,
        };
        self.show((profile, words, Stage::Offered { failure }), cx);
    }

    /// Nothing happens for a notification about something else, or for a button that was replaced.
    fn answered(&mut self, response: &SystemNotificationResponse, cx: &mut Context<Self>) {
        if !response.tag.starts_with(TAG) {
            return;
        }
        if response.action_id.is_none() {
            // Whoever clicks beside the button has not asked for a page in the browser.
            return main_window::open(cx);
        }
        let mut notices = self.notices.iter();
        let Some((profile, notice)) = notices.find(|(_, it)| it.tag == response.tag) else {
            return;
        };
        let profile = profile.clone();
        match notice.stage {
            Stage::Offered { .. } => self.sign_in(&profile, cx),
            Stage::Waiting(_) => self.dismiss(&profile, cx),
        }
    }

    fn sign_in(&mut self, profile: &str, cx: &mut Context<Self>) {
        let signing_in = (self.services.sign_in_to_aws)(profile.to_owned());
        let signing_in = self.services.bridge.run(signing_in);
        let signed_in_to = profile.to_owned();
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
        let words = Words {
            title: format!(
                "Finish signing in to AWS in your browser ({})",
                visible(profile)
            ),
            body: "The agent can go on once you are done.".to_owned(),
            button: CANCEL,
        };
        self.show((profile, words, Stage::Waiting(waiting)), cx);
    }

    fn ended(&mut self, (profile, signed_in): (&str, Result<(), String>), cx: &App) {
        let Err(reason) = signed_in else {
            return self.dismiss(profile, cx);
        };
        let reason = visible(&sentence(&reason));
        let words = Words {
            title: format!("Could not sign in to AWS ({})", visible(profile)),
            body: format!("{reason} The agent cannot go on yet."),
            button: SIGN_IN,
        };
        let failure = Some(reason);
        self.show((profile, words, Stage::Offered { failure }), cx);
    }

    /// In place of what was said about the profile before.
    fn show(&mut self, (profile, words, stage): (&str, Words, Stage), cx: &App) {
        self.shown += 1;
        let tag = SharedString::from(format!("{TAG}{}", self.shown));
        cx.show_system_notification(SystemNotification {
            tag: tag.clone(),
            title: words.title.into(),
            body: words.body.into(),
            actions: vec![SystemNotificationAction {
                id: words.button.id.into(),
                label: words.button.label.into(),
            }],
        });
        let notice = Notice { tag, stage };
        if let Some(before) = self.notices.insert(profile.to_owned(), notice) {
            cx.dismiss_system_notification(&before.tag).detach();
        }
    }

    /// Ends a sign-in that waits for the browser.
    fn dismiss(&mut self, profile: &str, cx: &App) {
        if let Some(notice) = self.notices.remove(profile) {
            cx.dismiss_system_notification(&notice.tag).detach();
        }
    }
}
