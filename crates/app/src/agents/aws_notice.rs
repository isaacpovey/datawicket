//! Tells the person that an agent cannot go on until they sign in to AWS.

use datawicket_runtime::ExpiredSession;
use gpui::{
    App, SharedString, SystemNotification, SystemNotificationAction, SystemNotificationResponse,
};
use tokio::sync::{
    broadcast::{self, error::RecvError},
    mpsc,
};

use super::{visible::visible, words::name_of};
use crate::{
    alert::{self, Afterwards},
    error::AppError,
    main_window,
    services::Services,
};

/// The profile follows, so that each has a notification of its own.
const TAG: &str = "aws-sign-in ";
const SIGN_IN: SharedString = SharedString::new_static("sign-in");

/// Follows the broker until the app quits.
pub fn show_expired_sessions(services: &Services, cx: &App) {
    let expired = services.broker.expired_sessions();
    let mut expired = services.bridge.stream(|sender| forward(expired, sender));
    cx.spawn(async move |cx| {
        loop {
            match expired.next().await {
                Ok(Some(session)) => cx.update(|cx| show(&session, cx)),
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

fn show(session: &ExpiredSession, cx: &App) {
    let ExpiredSession {
        profile,
        agent,
        name,
    } = session;
    let name = name_of((agent, name));
    let shown = visible(profile);
    cx.show_system_notification(SystemNotification {
        tag: format!("{TAG}{profile}").into(),
        title: format!("{name} needs you to sign in to AWS ({shown})").into(),
        body: "Signing in opens your browser. The agent can go on once you are done.".into(),
        actions: vec![SystemNotificationAction {
            id: SIGN_IN,
            label: "Sign in".into(),
        }],
    });
}

/// Nothing happens for a notification about something else.
pub fn answered((response, services): (&SystemNotificationResponse, &Services), cx: &mut App) {
    let Some(profile) = response.tag.strip_prefix(TAG) else {
        return;
    };
    // Whoever clicks beside the button has not asked for a page in the browser.
    if response.action_id.as_ref() != Some(&SIGN_IN) {
        return main_window::open(cx);
    }
    let signing_in = (services.sign_in_to_aws)(profile.to_owned());
    let signing_in = services.bridge.run(signing_in);
    cx.spawn(async move |cx| {
        let error = match signing_in.await {
            Ok(Ok(())) => return,
            Ok(Err(error)) => AppError::NotSignedInToAws(error),
            Err(panic) => AppError::BackgroundWork(panic),
        };
        cx.update(|cx| alert::show(error, Afterwards::KeepRunning, cx));
    })
    .detach();
}
