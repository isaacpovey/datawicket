use std::{
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};

use datawicket_aws::AwsError;
use datawicket_core::connection::{Connection, ConnectionId, SignIn};
use datawicket_runtime::{ConnectionError, ConnectionTest, PassedStep};
use datawicket_tunnel::{HostKey, TunnelError, UnlockKey};
use gpui::{ClipboardItem, Context, Task, Window};
use tokio::{sync::mpsc, task::JoinError};
use tokio_util::task::AbortOnDropHandle;

use super::{
    ConnectionForm, Saved,
    boxes::{forget, secret},
    steps::{Outcome, Passed, Steps},
    trouble::{Remedy, Trouble},
};
use crate::{
    error::AppError,
    sidebar::{EditedConnection, NewConnection},
};

const PROGRESS_INTERVAL: Duration = Duration::from_millis(100);
/// Two AWS profiles, the tunnel, the certificate and the sign-in.
const MOST_STEPS: usize = 5;

/// What the form waits for. Dropping it gives up.
pub struct Work {
    pub kind: WorkKind,
    _tasks: Vec<Task<()>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkKind {
    Test,
    Remedy,
}

/// A test, running or done.
pub struct Test {
    pub endpoint: Endpoint,
    pub steps: Steps,
    /// When the last step passed that shows its time.
    pub since: Instant,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Endpoint {
    Writer,
    Reader,
}

type Tested = Result<(), ConnectionError>;

impl ConnectionForm {
    pub(super) fn is_testing(&self) -> bool {
        self.work
            .as_ref()
            .is_some_and(|it| it.kind == WorkKind::Test)
    }

    /// What it found is about settings that are gone.
    pub(super) fn forget_test(&mut self, cx: &mut Context<Self>) {
        self.work = None;
        self.test = None;
        self.trouble = None;
        cx.notify();
    }

    pub(super) fn test(
        &mut self,
        endpoint: Endpoint,
        (window, cx): (&mut Window, &mut Context<Self>),
    ) {
        let Some(writer) = self.finished(window, cx) else {
            return;
        };
        let connection = match endpoint {
            Endpoint::Writer => writer.clone(),
            Endpoint::Reader => match super::routing::ReadFrom::address(&writer.target) {
                Some(address) => writer.at_reader(address),
                None => {
                    let Some(reader) = self.saved_reader(cx) else {
                        return;
                    };
                    reader
                }
            },
        };
        self.forget_test(cx);
        self.test = Some(Test {
            endpoint,
            steps: Steps::new(&connection, self.draft.picked.engine.descriptor()),
            since: Instant::now(),
        });
        let (passed, steps) = mpsc::channel(MOST_STEPS);
        let testing = self.run_test((writer, connection, passed), cx);
        self.follow_test((testing, steps), (window, cx));
    }

    fn run_test(
        &self,
        (writer, connection, passed): (Connection, Connection, mpsc::Sender<PassedStep>),
        cx: &Context<Self>,
    ) -> AbortOnDropHandle<Tested> {
        // A linked reader has its own credentials. A reader address shares the writer's.
        let is_shared = connection.id == writer.id;
        let typed = if is_shared {
            secret(&self.boxes.password, cx)
        } else {
            None
        };
        let connections = self.services.connections.clone();
        let saved = self.services.saved.clone();
        self.services.bridge.run(async move {
            let owner = if is_shared { &writer } else { &connection };
            let password = match (&connection.sign_in, typed) {
                (SignIn::Password, None) => saved.password_for(owner).await?,
                (_, password) => password,
            };
            let test = ConnectionTest {
                connection,
                password,
                passed,
            };
            connections.test(test).await
        })
    }

    fn follow_test(
        &mut self,
        (testing, mut steps): (AbortOnDropHandle<Tested>, mpsc::Receiver<PassedStep>),
        (window, cx): (&mut Window, &mut Context<Self>),
    ) {
        let follow = cx.spawn_in(window, async move |form, cx| {
            let mut tab = Ok(());
            while tab.is_ok()
                && let Some(step) = steps.recv().await
            {
                tab = form.update(cx, |form, cx| form.step_passed(step, cx));
            }
            let tested = testing.await;
            // The tab was closed.
            form.update_in(cx, |form, window, cx| {
                form.test_ended(tested, (window, cx));
            })
            .unwrap_or(());
        });
        let progress = cx.spawn(async move |form, cx| {
            let mut tab = Ok(());
            while tab.is_ok() {
                cx.background_executor().timer(PROGRESS_INTERVAL).await;
                tab = form.update(cx, |_, cx| cx.notify());
            }
        });
        self.work = Some(Work {
            kind: WorkKind::Test,
            _tasks: vec![follow, progress],
        });
    }

    fn step_passed(&mut self, step: PassedStep, cx: &mut Context<Self>) {
        let Some(test) = &mut self.test else {
            return;
        };
        let took = test.since.elapsed();
        // Its time is part of signing in.
        if step != PassedStep::Certificate {
            test.since = Instant::now();
        }
        test.steps.pass(Passed { step, took });
        cx.notify();
    }

    fn test_ended(
        &mut self,
        tested: Result<Tested, JoinError>,
        (window, cx): (&mut Window, &mut Context<Self>),
    ) {
        self.work = None;
        let outcome = match tested {
            Ok(Ok(())) => Outcome::Passed,
            Ok(Err(error)) => {
                self.show_trouble(Trouble::of_test(&error), (window, cx));
                Outcome::Failed(error)
            }
            Err(panic) => {
                self.test = None;
                self.show_trouble(Trouble::stopped(&panic.to_string()), (window, cx));
                return;
            }
        };
        if let Some(test) = &mut self.test {
            test.steps.outcome = outcome;
        }
        cx.notify();
    }

    fn show_trouble(&mut self, trouble: Trouble, (window, cx): (&mut Window, &mut Context<Self>)) {
        if let Some(Remedy::UnlockKey(_)) = trouble.remedy {
            let passphrase = &self.boxes.passphrase;
            passphrase.update(cx, |input, cx| input.focus(window, cx));
        }
        self.trouble = Some(trouble);
        self.scroll.scroll_to_bottom();
        cx.notify();
    }

    pub(super) fn apply(
        &mut self,
        remedy: Remedy,
        (window, cx): (&mut Window, &mut Context<Self>),
    ) {
        match remedy {
            Remedy::SignInToAws { profile } => {
                let signing_in = (self.services.sign_in_to_aws)(profile);
                let failed = |error: AwsError| Trouble::of_aws(&error);
                self.then_test((signing_in, failed), (window, cx));
            }
            Remedy::TrustHost(key) => self.trust_host(key, (window, cx)),
            Remedy::UnlockKey(_) => self.unlock_key(window, cx),
            Remedy::CopyCommand(command) => {
                cx.write_to_clipboard(ClipboardItem::new_string(command.to_owned()));
            }
        }
    }

    fn trust_host(&mut self, key: HostKey, (window, cx): (&mut Window, &mut Context<Self>)) {
        let tunnels = self.services.tunnels.clone();
        let trusting = async move { tunnels.trust_host(key).await };
        let failed = |error: TunnelError| Trouble::of_tunnel(&error);
        self.then_test((trusting, failed), (window, cx));
    }

    pub(super) fn unlock_key(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(key) = self.locked_key() else {
            return;
        };
        let Some(passphrase) = secret(&self.boxes.passphrase, cx) else {
            return;
        };
        forget(&self.boxes.passphrase, (window, cx));
        let tunnels = self.services.tunnels.clone();
        let unlocking = async move { tunnels.unlock_key(UnlockKey { key, passphrase }).await };
        let failed = |error: TunnelError| Trouble::of_tunnel(&error);
        self.then_test((unlocking, failed), (window, cx));
    }

    fn locked_key(&self) -> Option<PathBuf> {
        match self.trouble.as_ref()?.remedy.as_ref()? {
            Remedy::UnlockKey(key) => Some(key.clone()),
            Remedy::SignInToAws { .. } | Remedy::TrustHost(_) | Remedy::CopyCommand(_) => None,
        }
    }

    /// Tests again by itself once the work is done.
    fn then_test<E: Send + 'static>(
        &mut self,
        (work, failed): (
            impl Future<Output = Result<(), E>> + Send + 'static,
            impl FnOnce(E) -> Trouble + 'static,
        ),
        (window, cx): (&mut Window, &mut Context<Self>),
    ) {
        let Some(endpoint) = self.test.as_ref().map(|test| test.endpoint) else {
            return;
        };
        // The button that was pressed goes away.
        self.test_focus.focus(window, cx);
        let working = self.services.bridge.run(work);
        let follow = cx.spawn_in(window, async move |form, cx| {
            let trouble = match working.await {
                Ok(Ok(())) => None,
                Ok(Err(error)) => Some(failed(error)),
                Err(panic) => Some(Trouble::stopped(&panic.to_string())),
            };
            // The tab was closed.
            form.update_in(cx, |form, window, cx| {
                form.work = None;
                match trouble {
                    Some(trouble) => form.show_trouble(trouble, (window, cx)),
                    None => form.test(endpoint, (window, cx)),
                }
            })
            .unwrap_or(());
        });
        self.work = Some(Work {
            kind: WorkKind::Remedy,
            _tasks: vec![follow],
        });
        cx.notify();
    }

    /// Goes on when the tab is closed, so that no password stays behind without its connection.
    pub(super) fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_saving {
            return;
        }
        let Some(connection) = self.finished(window, cx) else {
            return;
        };
        if let Some(trouble) = self.reader_conflict(&connection, cx) {
            self.show_trouble(trouble, (window, cx));
            return;
        }
        let password = match connection.sign_in {
            SignIn::Password => secret(&self.boxes.password, cx),
            SignIn::None | SignIn::AwsIam { .. } => None,
        };
        let id = connection.id;
        let before = self.draft.origin.saved.clone();
        let saved = self.services.saved.clone();
        let saving = self.services.saved.track(async move {
            match before.map(Arc::unwrap_or_clone) {
                None => {
                    let new = NewConnection {
                        connection,
                        password,
                    };
                    saved.create(new).await
                }
                Some(before) => {
                    let edited = EditedConnection {
                        before,
                        now: connection,
                        password,
                    };
                    saved.update(edited).await
                }
            }
        });
        let saving = self.services.bridge.run(saving);
        self.work = None;
        self.is_saving = true;
        cx.notify();
        cx.spawn_in(window, async move |form, cx| {
            let saved = saving.await.map_err(AppError::BackgroundWork).flatten();
            form.update_in(cx, |form, window, cx| {
                form.save_ended((id, saved), (window, cx));
            })
            .unwrap_or(());
        })
        .detach();
    }

    fn save_ended(
        &mut self,
        (id, saved): (ConnectionId, Result<(), AppError>),
        (window, cx): (&mut Window, &mut Context<Self>),
    ) {
        self.is_saving = false;
        match saved {
            Ok(()) => {
                self.boxes.forget_secrets((window, cx));
                cx.emit(Saved(self.missing.map_or(id, |missing| missing.opens)));
            }
            Err(error) => self.show_trouble(Trouble::not_saved(&error), (window, cx)),
        }
    }
}
