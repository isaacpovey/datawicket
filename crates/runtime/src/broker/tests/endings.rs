use std::{
    pin::pin,
    sync::{Arc, Mutex},
    time::Duration,
};

use datawicket_access::Reason;
use datawicket_core::{
    connection::TabId,
    engine::{Column, EngineError, Stop},
    operation::Risk,
    value::Value,
};
use datawicket_store::{ApprovalDecision, RunOutcome, StoreError};
use datawicket_tunnel::TunnelError;
use futures_util::FutureExt;
use tokio_util::sync::CancellationToken;

use super::{
    database::FakeEngine,
    questions::question,
    scene::{ALLOW, ASK, CAREFUL, Scene, soon_enough},
};
use crate::{
    broker::{
        AgentFailure, BrokerError, Change, ChangeEnding, Changes, DecideError, DenyReason, Failure,
        Outcome, StoredRequest, Verdict,
        covers::Covers,
        gate::Supervised,
        journal::{Halt, Journal},
    },
    connections::{
        ConnectionError,
        tests::world::{eventually, soon},
    },
};

fn sources(changes: &Changes) -> Vec<(&str, ChangeEnding)> {
    let listed = changes.listed.iter();
    listed
        .map(|Change { operation, ending }| (operation.source.as_str(), *ending))
        .collect()
}

const DONE: ChangeEnding = ChangeEnding::Done { affected: Some(3) };

#[tokio::test]
async fn an_allowed_read_runs_read_only_at_once() {
    let scene = Scene::new().await;
    let source = "read orders\nrows 2\nprint hello\nnotice careful\nvalue last";
    let result = scene.outcome(source).await.done();
    assert_eq!(
        result.sets[0].columns,
        [Column {
            name: "id".to_owned(),
            type_name: "int4".to_owned(),
        }]
    );
    let rows = [[Value::Int32(0)], [Value::Int32(1)]];
    assert_eq!(result.sets[0].rows, rows);
    assert_eq!(result.output, ["hello"]);
    assert_eq!(result.notices, ["careful"]);
    assert_eq!(result.values[0].value, Value::Text("last".to_owned()));
    assert_eq!(result.took, Duration::from_millis(7));
    assert!(result.changes.is_empty() && !result.truncated);

    let [run] = &scene.database.runs()[..] else {
        panic!("it ran more than once")
    };
    assert!(run.read_only);
    assert_eq!(run.source, source);
    let [entry] = &scene.history().await[..] else {
        panic!("not one entry")
    };
    assert_eq!(entry.agent, Some(scene.agent.id));
    assert_eq!(entry.outcome, RunOutcome::Succeeded);
    assert!(scene.approvals().await.is_empty());
}

#[tokio::test]
async fn an_allowed_change_runs_and_is_reported() {
    let scene = Scene::new().await;
    let result = scene.outcome("read orders\nchange orders").await.done();
    assert_eq!(sources(&result.changes), [("change orders", DONE)]);
    assert!(!scene.database.runs()[0].read_only);
}

#[tokio::test]
async fn agents_get_no_more_than_the_limits() {
    let scene = Scene::new().await;
    let mut request = scene.request("read orders");
    request.limits.time = Duration::from_hours(9);
    request.limits.bytes = 9_000_000.try_into().ok();
    scene.client().submit(request).await.unwrap().done();
    let mut request = scene.request("read orders");
    request.limits.rows = 5.try_into().unwrap();
    scene.client().submit(request).await.unwrap().done();
    let limits: Vec<_> = scene.database.runs().iter().map(|run| run.limits).collect();
    assert_eq!(limits[0].rows.get(), 200);
    assert_eq!(limits[0].bytes.unwrap().get(), 100 * 1024);
    assert_eq!(limits[0].time, Duration::from_mins(5));
    assert_eq!(limits[1].rows.get(), 5);
}

#[tokio::test]
async fn a_result_is_cut_at_its_first_gap() {
    let scene = Scene::new().await;
    let result = scene.outcome("rows 30000\nprint short").await.done();
    let rows = result.sets[0].rows.len();
    assert!(rows > 1000 && rows < 30_000);
    assert!(result.output.is_empty());
    assert!(result.truncated);
}

/// Only sent without a limit on bytes, which every request of an agent has.
#[tokio::test]
async fn items_that_were_not_asked_for_cut_the_result() {
    let scene = Scene::new().await;
    let result = scene.outcome("value a\nmore b\nprint late").await.done();
    assert_eq!(result.values.len(), 1);
    assert!(result.output.is_empty());
    assert!(result.truncated);
}

#[tokio::test]
async fn a_denied_operation_sends_nothing() {
    let scene = Scene::new().await;
    let outcome = scene.outcome("read orders\ndrop shop").await;
    let Outcome::Denied { reason, changes } = outcome else {
        panic!("not denied: {outcome:?}")
    };
    assert_eq!(reason, DenyReason::Rule(Reason::DropsDatabase));
    assert!(changes.is_empty());
    assert!(scene.database.runs().is_empty());
    let [denied] = &scene.approvals().await[..] else {
        panic!("not written down once")
    };
    assert_eq!(denied.decision, ApprovalDecision::Denied);
    assert_eq!(denied.risk, Risk::High);
    assert_eq!(denied.source, "read orders\ndrop shop");
}

#[tokio::test(start_paused = true)]
async fn the_agent_hears_that_the_person_was_asked() {
    let scene = Scene::with(CAREFUL).await;
    let started = scene.world.elapsed();
    let outcome = scene.outcome("change orders").await;
    let Outcome::Pending {
        request,
        expires_at,
    } = outcome
    else {
        panic!("not pending: {outcome:?}")
    };
    assert_eq!(scene.world.elapsed() - started, Duration::from_secs(50));
    let question = scene.question().await;
    assert_eq!(question.request.id, request);
    assert_eq!(question.expires_at, expires_at);
    assert_eq!(expires_at - question.asked_at, Duration::from_mins(10));
    assert!(scene.database.runs().is_empty());

    scene.decide((&question, Verdict::RunOnce)).await.unwrap();
    let result = scene.result(request).await.unwrap().done();
    assert_eq!(sources(&result.changes), [("change orders", DONE)]);
    // It can be asked for again.
    scene.result(request).await.unwrap().done();
}

#[tokio::test]
async fn a_rejection_carries_the_note() {
    let scene = Scene::with(ASK).await;
    let call = scene.start("change orders");
    let question = scene.question().await;
    let note = Some("use the staging copy".to_owned());
    let verdict = Verdict::Reject { note: note.clone() };
    scene.decide((&question, verdict)).await.unwrap();
    let outcome = soon(call).await.unwrap().unwrap();
    assert!(matches!(outcome, Outcome::Rejected { note: given, .. } if given == note));
    assert!(scene.database.runs().is_empty());
    assert_eq!(
        scene.approvals().await[0].decision,
        ApprovalDecision::Rejected
    );
}

#[tokio::test(start_paused = true)]
async fn an_unanswered_question_expires() {
    let scene = Scene::with(ASK).await;
    let request = scene.pending("change orders").await;
    let question = scene.question().await;
    tokio::time::sleep(Duration::from_mins(8)).await;
    assert!(matches!(
        scene.result(request).await.unwrap(),
        Outcome::Pending { .. }
    ));
    assert!(matches!(
        scene.result(request).await.unwrap(),
        Outcome::Expired { .. }
    ));
    let late = scene.decide((&question, Verdict::RunOnce)).await;
    late.unwrap_err();
    assert!(scene.broker.approvals().borrow().is_empty());
    assert!(scene.database.runs().is_empty());
    let approvals = scene.approvals().await;
    assert_eq!(approvals.len(), 1);
    assert_eq!(approvals[0].decision, ApprovalDecision::Expired);
    assert_eq!(approvals[0].id, question.id.0);
}

#[tokio::test]
async fn a_script_that_changed_data_is_not_started_again() {
    let scene = Scene::with(ALLOW).await;
    let high_asks = datawicket_access::Levels {
        high: datawicket_access::Effect::Ask,
        ..ALLOW
    };
    scene.set_levels(high_asks).await;
    let source = "change orders\nsurprise change carts\nsurprise high orders\nchange never";
    let outcome = scene.outcome(source).await;
    let Outcome::StoppedPartWay { changes, needs } = outcome else {
        panic!("not stopped part way: {outcome:?}")
    };
    assert_eq!(
        sources(&changes),
        [("change orders", DONE), ("change carts", DONE)]
    );
    assert_eq!(needs.source, "high orders");
    assert_eq!(needs.risk, Risk::High);
    assert!(scene.broker.approvals().borrow().is_empty());
    assert!(scene.approvals().await.is_empty());
    assert_eq!(scene.database.sent(), ["change orders", "change carts"]);
}

#[tokio::test]
async fn a_change_nobody_told_about_still_counts() {
    let scene = Scene::new().await;
    let outcome = scene
        .outcome("silent change orders\nsurprise high orders")
        .await;
    let Outcome::StoppedPartWay { changes, .. } = outcome else {
        panic!("not stopped part way: {outcome:?}")
    };
    let maybe = ChangeEnding::MayHaveRun;
    assert_eq!(sources(&changes), [("change orders", maybe)]);
}

#[tokio::test]
async fn a_failure_says_what_may_have_run() {
    let scene = Scene::new().await;
    let maybe = ChangeEnding::MayHaveRun;
    for (source, expected) in [
        ("fail", vec![]),
        ("change a\nfail", vec![("change a", DONE)]),
        (
            "change a\nbroken change b",
            vec![("change a", DONE), ("change b", maybe)],
        ),
    ] {
        let outcome = scene.outcome(source).await;
        let Outcome::Failed { error, changes } = outcome else {
            panic!("not failed: {outcome:?}")
        };
        assert!(matches!(
            error,
            AgentFailure::Statement { .. } | AgentFailure::Lost
        ));
        assert_eq!(sources(&changes), expected);
    }
}

#[tokio::test(start_paused = true)]
async fn the_time_limit_is_for_the_whole_run() {
    let scene = Scene::new().await;
    let limit = Duration::from_secs(30);
    let unconfirmed = || AgentFailure::StopUnconfirmed(Stop::TimedOut(limit));
    let maybe = ChangeEnding::MayHaveRun;
    for (source, expected, second) in [
        ("wait", AgentFailure::TimedOut(limit), None),
        ("deaf", unconfirmed(), None),
        ("cut", unconfirmed(), None),
        ("slow change carts", unconfirmed(), Some(maybe)),
        ("unanswered change carts", unconfirmed(), Some(maybe)),
    ] {
        let outcome = scene.outcome(&format!("change orders\n{source}")).await;
        let Outcome::Failed { error, changes } = outcome else {
            panic!("not failed: {outcome:?}")
        };
        assert_eq!(error, expected, "{source}");
        let second = second.map(|ending| ("change carts", ending));
        let changed: Vec<_> = [("change orders", DONE)]
            .into_iter()
            .chain(second)
            .collect();
        assert_eq!(sources(&changes), changed, "{source}");
    }
}

#[tokio::test(start_paused = true)]
async fn a_run_that_was_given_up_on_sends_nothing_more() {
    let scene = Scene::new().await;
    let outcome = scene.outcome("deaf\nread orders").await;
    assert!(matches!(outcome, Outcome::Failed { .. }));
    scene.goes_on();
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert!(scene.database.sent().is_empty());
}

#[tokio::test]
async fn every_run_has_a_tab_of_its_own_that_is_closed() {
    let scene = Scene::with(ALLOW).await;
    for _ in 0..2 {
        scene.outcome("high begin").await.done();
    }
    let tabs: Vec<_> = scene.database.runs().iter().map(|run| run.tab).collect();
    assert_ne!(tabs[0], tabs[1]);
    crate::connections::tests::world::eventually(|| {
        *scene.database.closed_tabs.lock().unwrap() == tabs
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn an_answer_after_the_time_limit_is_too_late() {
    let scene = Scene::new().await;
    let call = scene.start("change orders\nslow change carts\nprint late");
    tokio::time::sleep(Duration::from_secs(35)).await;
    scene.goes_on();
    let outcome = call.await.unwrap().unwrap();
    let Outcome::Failed { error, changes } = outcome else {
        panic!("not failed: {outcome:?}")
    };
    assert_eq!(error, AgentFailure::TimedOut(Duration::from_secs(30)));
    // The end of the second one was told after the time was up.
    assert_eq!(
        sources(&changes),
        [("change orders", DONE), ("change carts", DONE)]
    );
}

impl Scene {
    fn supervised(&self, (source, limit): (&str, Duration)) -> Arc<Supervised> {
        let mut request = StoredRequest::clone(&question(Risk::Read).request);
        request.agent = self.agent.id;
        request.connection = self.connection.clone();
        request.source = source.to_owned();
        request.limits.time = limit;
        let covers = Covers::Rules {
            expected: Risk::Change,
        };
        Arc::new(Supervised {
            desk: Arc::clone(&self.broker.desk),
            request: Arc::new(request),
            covers,
            cancel: CancellationToken::new(),
            journal: Mutex::new(Journal::new(covers)),
        })
    }
}

#[tokio::test]
async fn the_rows_of_a_run_that_ends_as_its_access_does_are_held_back() {
    let scene = Scene::new().await;
    let run = scene.supervised(("wait\nchange orders\nrows 3", Duration::from_secs(30)));
    let session = FakeEngine(Arc::clone(&scene.database)).session();
    let changes = scene.world.store.changes();
    let mut following = pin!(run.follow_to_its_end((&*session, TabId::generate(), changes)));
    assert!(following.as_mut().now_or_never().is_none());
    scene.goes_on();
    eventually(|| scene.database.runs_ended() == 1).await;
    // Nobody looked at the end yet, and now the access is over too.
    let (agent, connection) = (scene.agent.id, scene.connection.id);
    scene.agents().hide(agent, connection).await.unwrap();
    following.await.0.unwrap();
    let closed = run.journal().close();
    let hidden = DenyReason::Rule(Reason::ConnectionHidden);
    assert!(matches!(closed.halt, Some(Halt::Denied(reason)) if reason == hidden));
    assert_eq!(sources(&closed.changes), [("change orders", DONE)]);
}

#[tokio::test(start_paused = true)]
async fn a_run_that_ends_as_its_time_does_is_too_late() {
    let scene = Scene::new().await;
    let limit = Duration::from_secs(30);
    let run = scene.supervised(("wait\nprint late", limit));
    let session = FakeEngine(Arc::clone(&scene.database)).session();
    let changes = scene.world.store.changes();
    let mut following = pin!(run.follow_to_its_end((&*session, TabId::generate(), changes)));
    assert!(following.as_mut().now_or_never().is_none());
    scene.goes_on();
    scene.settles().await;
    // Nobody looked at the end yet, and now the time is over too.
    tokio::time::advance(limit).await;
    following.await.0.unwrap();
    let halt = run.journal().close().halt;
    assert!(matches!(halt, Some(Halt::TimedOut(after)) if after == limit));
}

#[tokio::test(start_paused = true)]
async fn an_expiry_that_cannot_be_written_down_is_heard_of() {
    let scene = Scene::with(ASK).await;
    let request = scene.pending("change orders").await;
    scene.world.execute("drop table approvals");
    tokio::time::sleep(Duration::from_mins(10)).await;
    let outcome = scene.result(request).await.unwrap();
    assert!(matches!(outcome, Outcome::Failed { .. }), "{outcome:?}");
}

#[tokio::test]
async fn a_denial_in_the_middle_is_written_down() {
    let scene = Scene::new().await;
    let outcome = scene.outcome("change orders\nsurprise drop shop").await;
    let Outcome::Denied { changes, .. } = outcome else {
        panic!("not denied: {outcome:?}")
    };
    assert_eq!(sources(&changes), [("change orders", DONE)]);
    let approvals = scene.approvals().await;
    assert_eq!(approvals.len(), 1);
    assert_eq!(approvals[0].decision, ApprovalDecision::Denied);
    assert_eq!(approvals[0].risk, Risk::High);
}

#[tokio::test]
async fn a_denial_that_cannot_be_written_down_still_tells_the_changes() {
    let scene = Scene::new().await;
    let call = scene.start("change orders\nwait\nsurprise drop shop");
    scene.sees(&["change orders"]).await;
    scene.world.execute("drop table approvals");
    scene.goes_on();
    let outcome = soon(call).await.unwrap().unwrap();
    let Outcome::Failed { error, changes } = outcome else {
        panic!("not failed: {outcome:?}")
    };
    assert_eq!(error, AgentFailure::Internal);
    assert_eq!(sources(&changes), [("change orders", DONE)]);
}

#[tokio::test]
async fn only_the_start_of_a_denied_source_is_written_down() {
    let scene = Scene::with(ASK).await;
    let long = "é".repeat(10_000);
    let (denied, rejected) = (format!("drop {long}"), format!("change {long}"));
    scene.outcome(&denied).await;
    let call = scene.start(&rejected);
    let question = scene.question().await;
    let reject = Verdict::Reject { note: None };
    scene.decide((&question, reject)).await.unwrap();
    soon(call).await.unwrap().unwrap();
    let mut sources: Vec<_> = scene
        .approvals()
        .await
        .into_iter()
        .map(|approval| approval.source)
        .collect();
    sources.sort_by_key(String::len);
    assert_eq!(sources[0], denied[..4095]);
    assert_eq!(sources[1], rejected);
}

/// Some are allowed and one is asked about, so nothing runs before the answer.
#[tokio::test]
async fn the_strictest_answer_is_for_the_whole_request() {
    let scene = Scene::with(CAREFUL).await;
    let source = "read orders\nchange orders\nread carts";
    let call = scene.start(source);
    let question = scene.question().await;
    assert_eq!(question.operations.len(), 3);
    assert!(scene.database.runs().is_empty());
    scene.decide((&question, Verdict::RunOnce)).await.unwrap();
    let result = soon(call).await.unwrap().unwrap().done();
    assert_eq!(sources(&result.changes), [("change orders", DONE)]);
    assert_eq!(scene.database.sent().join("\n"), source);
}

#[tokio::test]
async fn a_thousand_operations_are_enough() {
    let scene = Scene::new().await;
    scene.outcome(&"read a\n".repeat(1000)).await.done();
    let outcome = scene.outcome(&"read a\n".repeat(1001)).await;
    let error = AgentFailure::TooManyOperations;
    assert!(matches!(outcome, Outcome::Failed { error: why, .. } if why == error));
    assert_eq!(scene.database.runs().len(), 1);
}

#[tokio::test]
async fn an_agent_never_hears_where_a_connection_leads() {
    let scene = Scene::new().await;
    let unreachable = EngineError::Unreachable {
        host: "db.shop.example".to_owned(),
    };
    *scene.database.refusal.lock().unwrap() = Some(unreachable);
    let outcome = scene.outcome("read orders").await;
    let error = AgentFailure::CannotConnect;
    assert!(matches!(outcome, Outcome::Failed { error: why, .. } if why == error));
    let refused = scene
        .client()
        .catalog((scene.connection.id, soon_enough()))
        .await;
    let error = AgentFailure::CannotConnect;
    assert!(matches!(refused, Err(BrokerError::Failed(why)) if why == error));
}

#[tokio::test]
async fn the_person_hears_all_of_it() {
    let scene = Scene::with(ASK).await;
    let call = scene.start("change orders\nfail");
    let question = scene.question().await;
    scene.decide((&question, Verdict::RunOnce)).await.unwrap();
    soon(call).await.unwrap().unwrap();
    let outcome = scene.broker.finished(question.request.id).await;
    assert!(matches!(
        outcome,
        Some(Outcome::Failed {
            error: Failure::Running(EngineError::Query { .. }),
            ..
        })
    ));
}

fn query(code: Option<&str>) -> EngineError {
    EngineError::Query {
        message: "no such table".to_owned(),
        code: code.map(str::to_owned),
        position: Some(3),
    }
}

fn statement(code: Option<&str>) -> AgentFailure {
    AgentFailure::Statement {
        message: "no such table".to_owned(),
        code: code.map(str::to_owned),
        position: Some(3),
    }
}

const PROFILE: &str = "shop-production";

#[test]
fn a_failed_run_is_reduced_to_its_kind() {
    let profile = PROFILE.to_owned();
    let host = "db.shop.example".to_owned();
    let expired = EngineError::AwsSessionExpired { profile };
    for (error, expected) in [
        (query(Some("42P01")), statement(Some("42P01"))),
        (expired, AgentFailure::AwsSessionExpired),
        (EngineError::Driver(host), AgentFailure::Internal),
        (EngineError::Lost, AgentFailure::Lost),
        (
            EngineError::StopUnconfirmed(Stop::Cancelled),
            AgentFailure::StopUnconfirmed(Stop::Cancelled),
        ),
    ] {
        assert_eq!(AgentFailure::from(Failure::Running(error)), expected);
    }
    let saved = Failure::from(StoreError::Tampered);
    assert_eq!(AgentFailure::from(saved), AgentFailure::Internal);
}

/// The server has seen no statement yet, so its code is about the connection.
#[test]
fn before_any_statement_only_the_source_is_to_blame() {
    for (code, expected) in [
        (None, statement(None)),
        (Some("3D000"), AgentFailure::CannotConnect),
    ] {
        let failure = Failure::before_any_statement(query(code));
        assert_eq!(AgentFailure::from(failure), expected);
    }
}

#[test]
fn a_connection_that_does_not_open_is_reduced_to_its_kind() {
    let limit = Duration::from_secs(1);
    let expired = || EngineError::AwsSessionExpired {
        profile: PROFILE.to_owned(),
    };
    let tunnel = TunnelError::AwsSessionExpired {
        profile: PROFILE.to_owned(),
    };
    for (error, expected) in [
        (query(None).into(), AgentFailure::CannotConnect),
        (
            EngineError::SignInRefused.into(),
            AgentFailure::CannotSignIn,
        ),
        (
            EngineError::TimedOut(limit).into(),
            AgentFailure::TimedOut(limit),
        ),
        (expired().into(), AgentFailure::AwsSessionExpired),
        (tunnel.into(), AgentFailure::AwsSessionExpired),
        (
            ConnectionError::NoPassword(datawicket_core::connection::ConnectionId::generate()),
            AgentFailure::CannotSignIn,
        ),
    ] {
        assert_eq!(AgentFailure::from(Failure::Opening(error)), expected);
    }
}

#[tokio::test]
async fn shutting_down_cancels_what_runs_and_starts_nothing_else() {
    let scene = Scene::with(CAREFUL).await;
    // Every preview goes on until it is stopped.
    scene.database.shows.send_replace(0);
    let running = scene.start("read orders\nwait\nread customers");
    scene.sees(&["read orders"]).await;
    let approved = scene.start("change orders\nwait\nchange customers");
    let question = scene.question().await;
    scene.decide((&question, Verdict::RunOnce)).await.unwrap();
    scene.sees(&["read orders", "change orders"]).await;
    let unanswered = scene.start("change shops");
    let question = scene.question().await;
    eventually(|| scene.database.shows.receiver_count() == 1).await;

    soon(scene.broker.shut_down()).await;
    assert!(scene.broker.approvals().borrow().is_empty());
    assert_eq!(scene.database.shows.receiver_count(), 0);
    let answered = scene.decide((&question, Verdict::RunOnce)).await;
    assert!(matches!(answered, Err(DecideError::NotWaiting)));
    soon(scene.broker.shut_down()).await;

    for (call, changed) in [(running, 0), (approved, 1), (unanswered, 0)] {
        let outcome = soon(call).await.unwrap().unwrap();
        let Outcome::Failed { error, changes } = outcome else {
            panic!("not cancelled: {outcome:?}")
        };
        assert!(matches!(error, AgentFailure::Cancelled));
        assert_eq!(changes.listed.len(), changed);
    }
    let refused = scene.submit("read shops").await;
    assert!(matches!(refused, Err(BrokerError::Ending)));
    assert_eq!(scene.database.sent(), ["read orders", "change orders"]);
}
