use std::sync::Arc;

use datawicket_aws::AwsError;
use datawicket_core::engine::EngineError;

use super::*;
use crate::{
    services::SignInToAws,
    test_world::{connection, script_connection},
};

const PROFILE: &str = "shop-prod-reader";

fn expired(world: &World) {
    *world.database.refuses.lock().unwrap() = Some(EngineError::AwsSessionExpired {
        profile: PROFILE.to_owned(),
    });
}

impl Open<'_> {
    /// The errors on screen, each with the profile that it offers to sign in to.
    fn offers(&mut self) -> Vec<Option<String>> {
        self.console.read_with(self.cx, |console, _| {
            let shown = console.shown.as_ref();
            let failure = shown.and_then(|shown| shown.failure.as_ref());
            let problems = console.problem.iter().chain(failure);
            problems.map(|it| it.expired_profile.clone()).collect()
        })
    }

    fn offered(&mut self) -> Option<String> {
        self.offers().into_iter().flatten().next()
    }

    #[track_caller]
    fn sign_in_with(&mut self, sign_in: SignInToAws) {
        self.console.update(self.cx, |console, _| {
            console.services.sign_in_to_aws = sign_in;
        });
        self.sign_in();
    }

    #[track_caller]
    fn sign_in(&mut self) {
        let profile = self.offered().unwrap();
        self.console.update_in(self.cx, |console, window, cx| {
            console.sign_in_to_aws(profile, (window, cx));
        });
    }
}

#[gpui::test]
fn after_signing_in_to_aws_the_run_goes_on(cx: &mut TestAppContext) {
    for (connection, text) in [
        (connection(Environment::Production), "select 1"),
        (script_connection(Environment::Production), "find users"),
    ] {
        let world = World::of(vec![connection]);
        expired(&world);
        let mut open = open(&world, text, cx);
        open.run_all();
        open.wait_for_end();
        assert_eq!(open.offered().as_deref(), Some(PROFILE));
        assert!(open.ran().is_empty());

        open.sign_in();
        open.wait_until_sent(text);
        open.wait_for_end();
        assert_eq!(open.ran(), [text]);
        assert_eq!(open.offered(), None);
        assert_eq!(*world.database.signed_in_to.lock().unwrap(), [PROFILE]);
    }
}

#[gpui::test]
fn after_signing_in_to_aws_a_change_on_production_is_still_asked_about(cx: &mut TestAppContext) {
    let world = World::new(&[Environment::Production]);
    expired(&world);
    let mut open = open(&world, "drop table orders", cx);
    open.toggle_access();
    open.run_all();
    open.wait_for_end();
    open.sign_in();
    open.wait_for_question();
    assert!(open.ran().is_empty());
    open.say_yes();
    open.wait_for_end();
    assert_eq!(open.ran(), ["drop table orders"]);
}

#[gpui::test]
fn signing_in_to_aws_runs_nothing_that_was_decided_differently_since(cx: &mut TestAppContext) {
    type Change = fn(&mut Open<'_>);
    let changes: [Change; 4] = [
        |open| open.toggle_access(),
        |open| open.cx.simulate_input("x"),
        |open| {
            open.cx.simulate_keystrokes("cmd-a");
            open.cx.simulate_input("x");
        },
        |open| {
            open.console.update(open.cx, |console, cx| {
                console.choose_database("audit".to_owned(), cx);
            });
        },
    ];
    for change in changes {
        let world = World::of(vec![script_connection(Environment::Production)]);
        expired(&world);
        let mut open = open(&world, "find users", cx);
        open.run_all();
        open.wait_for_end();
        change(&mut open);
        open.sign_in();
        open.wait_for_end();
        assert!(open.ran().is_empty());
        assert_eq!(open.offers(), [None]);
    }
}

#[gpui::test]
fn signing_in_to_aws_repeats_nothing_that_had_started(cx: &mut TestAppContext) {
    let world = World::new(&[Environment::Development]);
    let mut open = open_writable(&world, "update orders; fail here", cx);
    open.run_all();
    open.wait_for_end();
    let ran = open.ran();
    open.console.update_in(open.cx, |console, window, cx| {
        console.sign_in_to_aws(PROFILE.to_owned(), (window, cx));
    });
    open.wait_for_end();
    assert_eq!(open.ran(), ran);
}

#[gpui::test]
fn a_sign_in_to_aws_that_is_cancelled_or_fails_runs_nothing(cx: &mut TestAppContext) {
    for (connection, text) in [
        (connection(Environment::Production), "select 1"),
        (script_connection(Environment::Production), "find users"),
    ] {
        let world = World::of(vec![connection]);
        expired(&world);
        let mut open = open(&world, text, cx);
        open.run_all();
        open.wait_for_end();

        open.sign_in_with(Arc::new(|_| Box::pin(std::future::pending())));
        open.cx.run_until_parked();
        assert!(open.is_working());
        open.cx.simulate_keystrokes("cmd-.");
        open.wait_for_end();
        assert_eq!(open.offered().as_deref(), Some(PROFILE));

        open.sign_in_with(Arc::new(|profile| {
            Box::pin(async { Err(AwsError::SignInFailed { profile }) })
        }));
        open.wait_for_end();
        assert_eq!(open.offers(), [Some(PROFILE.to_owned())]);
        assert!(open.ran().is_empty());

        *world.database.refuses.lock().unwrap() = None;
        open.sign_in_with(Arc::new(|_| Box::pin(async { Ok(()) })));
        open.wait_until_sent(text);
        open.wait_for_end();
        assert_eq!(open.ran(), [text]);
    }
}

#[gpui::test]
fn a_sign_in_to_aws_that_ends_as_it_is_cancelled_runs_nothing(cx: &mut TestAppContext) {
    let world = World::new(&[Environment::Development]);
    expired(&world);
    let mut open = open_writable(&world, "update orders", cx);
    open.run_all();
    open.wait_for_end();

    *world.database.refuses.lock().unwrap() = None;
    let browser = Arc::new(tokio::sync::Notify::new());
    let (signed_in, is_signed_in) = std::sync::mpsc::channel();
    let finished = Arc::clone(&browser);
    open.sign_in_with(Arc::new(move |_| {
        let (finished, signed_in) = (Arc::clone(&finished), signed_in.clone());
        Box::pin(async move {
            finished.notified().await;
            signed_in.send(()).unwrap();
            Ok(())
        })
    }));
    open.cx.run_until_parked();
    browser.notify_one();
    is_signed_in.recv().unwrap();
    // Time for the answer to reach the tab, which looks at it only when the test waits.
    std::thread::sleep(std::time::Duration::from_millis(50));
    open.console
        .update(open.cx, |console, cx| console.cancel(cx));
    open.wait_for_end();
    assert!(open.ran().is_empty());
    assert_eq!(open.offered().as_deref(), Some(PROFILE));
}
