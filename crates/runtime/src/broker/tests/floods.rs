//! Many requests, requests of others, and callers that leave.

use std::{pin::pin, sync::Arc, time::Duration};

use datawicket_core::{
    connection::{AgentId, RequestId},
    engine::EngineError,
};
use datawicket_store::Agent;
use futures_util::FutureExt;
use time::OffsetDateTime;
use tokio_util::sync::CancellationToken;

use super::{
    questions::begin,
    scene::{ALLOW, ASK, Scene, soon_enough, verified},
};
use crate::{
    broker::{
        AgentAccess, BrokerError, DecideError, Failure, Moment, Outcome, StoredRequest, Verdict,
        question::Doubt, requests::Requests,
    },
    connections::tests::world::{eventually, soon},
};

#[tokio::test]
async fn four_requests_run_at_once() {
    let scene = Scene::with(ALLOW).await;
    let calls: Vec<_> = (0..4).map(|_| scene.start("read orders\nwait")).collect();
    scene.sees(&["read orders"; 4]).await;
    let refused = scene.submit("read orders").await;
    assert!(matches!(refused, Err(BrokerError::TooManyRunning)));
    scene.goes_on();
    for call in calls {
        soon(call).await.unwrap().unwrap().done();
    }
    scene.outcome("read orders").await.done();
}

#[tokio::test]
async fn ten_requests_wait_at_once() {
    let mut scene = Scene::with(ASK).await;
    let mut waiting = scene.broker.approvals();
    for count in 1..=10 {
        drop(scene.start("change orders"));
        drop(
            soon(waiting.wait_for(|all| all.len() == count))
                .await
                .unwrap(),
        );
    }
    let refused = scene.submit("change orders").await;
    assert!(matches!(refused, Err(BrokerError::TooManyWaiting)));

    let mut other = scene.agent.clone();
    other.id = AgentId::generate();
    other.identity = verified("com.example.other");
    scene.save_agent(&other).await;
    scene.agent = other;
    let call = scene.start("change orders");
    drop(soon(waiting.wait_for(|all| all.len() == 11)).await.unwrap());
    call.abort();
}

#[tokio::test]
async fn approving_does_not_get_around_the_limit() {
    let scene = Scene::with(ASK).await;
    let mut waiting = scene.broker.approvals();
    for count in 1..=5 {
        drop(scene.start("change orders\nwait"));
        drop(
            soon(waiting.wait_for(|all| all.len() == count))
                .await
                .unwrap(),
        );
    }
    let questions = waiting.borrow().clone();
    for question in &questions[..4] {
        scene.decide((question, Verdict::RunOnce)).await.unwrap();
    }
    let fifth = scene.decide((&questions[4], Verdict::RunOnce)).await;
    assert!(matches!(fifth, Err(DecideError::TooManyRunning)));
    assert_eq!(waiting.borrow().len(), 1);
    scene.goes_on();
    eventually(|| scene.database.sent().len() == 4).await;
    eventually(|| scene.database.closed_tabs.lock().unwrap().len() == 4).await;
    scene
        .decide((&questions[4], Verdict::RunOnce))
        .await
        .unwrap();
}

#[tokio::test]
async fn long_sources_and_reasons_are_refused() {
    let scene = Scene::with(ALLOW).await;
    let long = scene.submit(&"x".repeat(1024 * 1024 + 1)).await;
    assert!(matches!(long, Err(BrokerError::SourceTooLong)));
    for (length, is_fine) in [(1000, true), (1001, false)] {
        let mut request = scene.request("read orders");
        request.reason = "é".repeat(length);
        let outcome = scene.client().submit(request).await;
        assert_eq!(outcome.is_ok(), is_fine);
    }
}

#[tokio::test(start_paused = true)]
async fn another_agent_gets_nothing() {
    let mut scene = Scene::with(ASK).await;
    let request = scene.pending("change orders").await;
    let other = Agent {
        id: AgentId::generate(),
        identity: verified("com.example.other"),
        ..scene.agent.clone()
    };
    scene.save_agent(&other).await;
    let asker = std::mem::replace(&mut scene.agent, other);
    let refused = scene.result(request).await;
    assert!(matches!(refused, Err(BrokerError::UnknownRequest)));
    scene.agent = asker;
    let outcome = scene.result(request).await.unwrap();
    assert!(matches!(outcome, Outcome::Pending { .. }));
}

#[tokio::test(start_paused = true)]
async fn a_result_goes_only_to_an_agent_that_still_has_access() {
    let scene = Scene::with(ASK).await;
    let request = scene.pending("change orders").await;
    let question = scene.question().await;
    scene.decide((&question, Verdict::RunOnce)).await.unwrap();
    scene.result(request).await.unwrap().done();

    let hidden = Agent {
        connections: [].into(),
        ..scene.agent.clone()
    };
    scene.save_agent(&hidden).await;
    let refused = scene.result(request).await;
    assert!(matches!(refused, Err(BrokerError::Denied(_))));
    scene.save_agent(&scene.agent).await;
    let paused = AgentAccess::Paused;
    scene.broker.set_agent_access(paused).await.unwrap();
    let refused = scene.result(request).await;
    assert!(matches!(refused, Err(BrokerError::Paused)));
}

#[tokio::test(start_paused = true)]
async fn ten_calls_wait_for_a_result_at_once() {
    let scene = Scene::with(ASK).await;
    let request = scene.pending("change orders").await;
    let client = scene.client();
    let calls = (0..11).map(|_| client.result((request, soon_enough())));
    let answers = futures_util::future::join_all(calls).await;
    let refused = |answer: &Result<_, _>| matches!(answer, Err(BrokerError::TooManyWaiting));
    assert_eq!(answers.iter().filter(|it| refused(it)).count(), 1);
    scene.result(request).await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn a_result_is_kept_for_ten_minutes() {
    let scene = Scene::with(ASK).await;
    let request = scene.pending("change orders").await;
    let question = scene.question().await;
    scene.decide((&question, Verdict::RunOnce)).await.unwrap();
    scene.broker.finished(request).await.unwrap().done();
    tokio::time::sleep(Duration::from_mins(9)).await;
    scene.result(request).await.unwrap().done();
    // Tokio's clock stands still while the Mac sleeps.
    scene.world.clock.sleep(Duration::from_mins(1));
    let gone = scene.result(request).await;
    assert!(matches!(gone, Err(BrokerError::UnknownRequest)));
}

#[tokio::test(start_paused = true)]
async fn nobody_has_to_ask_for_an_old_result_to_go() {
    let scene = Scene::with(ASK).await;
    let request = scene.pending("change orders").await;
    let question = scene.question().await;
    let reject = Verdict::Reject { note: None };
    scene.decide((&question, reject)).await.unwrap();
    let kept = || scene.broker.desk.requests.ids().contains(&request);
    tokio::time::sleep(Duration::from_secs(599)).await;
    assert!(kept());
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert!(!kept());
}

#[tokio::test]
async fn an_answer_that_was_handed_over_is_not_kept() {
    let scene = Scene::with(ALLOW).await;
    scene.outcome("read orders\nprint secret").await.done();
    assert_eq!(scene.broker.desk.requests.ids(), []);
}

#[tokio::test(start_paused = true)]
async fn the_oldest_results_go_first_when_they_are_too_large() {
    let requests = Requests::new();
    let mut kept = vec![];
    for second in 1..=3 {
        kept.push(keep((&requests, second)).await);
    }
    assert_eq!(requests.ids(), kept[1..]);
}

fn large(second: i64) -> (Outcome, OffsetDateTime) {
    let note = Some("x".repeat(20 * 1024 * 1024));
    let at = OffsetDateTime::UNIX_EPOCH + time::Duration::seconds(second);
    let asked = Moment::BeforeItRan;
    (Outcome::Rejected { note, asked }, at)
}

/// The end of a request whose call was over before.
async fn keep((requests, second): (&Requests, i64)) -> RequestId {
    let (id, ended) = begin(requests);
    let now = Some(tokio::time::Instant::now());
    let running = requests.wait_for((id, ended, now)).await;
    assert!(matches!(running, Some(Outcome::Running { .. })));
    let (outcome, at) = large(second);
    requests.finish((id, outcome, at)).unwrap();
    id
}

#[tokio::test(start_paused = true)]
async fn what_its_caller_takes_at_once_pushes_nothing_out() {
    let requests = Requests::new();
    let kept = [keep((&requests, 1)).await, keep((&requests, 2)).await];
    let (id, ended) = begin(&requests);
    let (outcome, at) = large(3);
    assert!(requests.finish((id, outcome, at)).is_none());
    assert_eq!(requests.ids(), kept);
    let outcome = requests.wait_for((id, ended, None)).await;
    assert!(matches!(outcome, Some(Outcome::Rejected { .. })));
}

#[tokio::test(start_paused = true)]
async fn whoever_waits_gets_a_result_that_is_not_kept() {
    let requests = Requests::new();
    let (id, ended) = begin(&requests);
    let now = Some(tokio::time::Instant::now());
    requests.wait_for((id, ended, now)).await.unwrap();
    let mut waiting = pin!(requests.wait((id, None)));
    assert!(waiting.as_mut().now_or_never().is_none());
    let (outcome, at) = large(1);
    requests.finish((id, outcome, at)).unwrap();
    for second in 2..=3 {
        keep((&requests, second)).await;
    }
    assert!(!requests.ids().contains(&id));
    let outcome = waiting.await;
    assert!(matches!(outcome, Some(Outcome::Rejected { .. })));
}

#[tokio::test]
async fn a_run_stops_when_its_caller_leaves() {
    let scene = Scene::with(ALLOW).await;
    let call = scene.start("read orders\nwait\nread carts");
    scene.sees(&["read orders"]).await;
    call.abort();
    eventually(|| !scene.database.closed_tabs.lock().unwrap().is_empty()).await;
    assert_eq!(scene.database.sent(), ["read orders"]);
}

#[tokio::test]
async fn an_engine_that_goes_on_after_its_caller_left_is_refused() {
    let scene = Scene::with(ALLOW).await;
    let call = scene.start("read orders\ndeaf\nread carts");
    scene.sees(&["read orders"]).await;
    call.abort();
    soon(call).await.unwrap_err();
    scene.goes_on();
    eventually(|| !scene.database.closed_tabs.lock().unwrap().is_empty()).await;
    assert_eq!(scene.database.sent(), ["read orders"]);
}

#[tokio::test]
async fn connecting_stops_when_the_caller_leaves() {
    let scene = Scene::with(ALLOW).await;
    scene.database.answers.send_replace(false);
    let call = scene.start("read orders");
    eventually(|| scene.database.answers.receiver_count() > 0).await;
    call.abort();
    eventually(|| scene.database.answers.receiver_count() == 0).await;
}

#[tokio::test]
async fn nobody_is_asked_for_a_caller_that_left() {
    let scene = Scene::with(ASK).await;
    let call = scene.start("change orders");
    let question = scene.question().await;
    let desk = Arc::clone(&scene.broker.desk);
    let (id, ended) = begin(&desk.requests);
    let doubt = Doubt {
        request: Arc::new(StoredRequest {
            id,
            ..StoredRequest::clone(&question.request)
        }),
        operations: question.operations.clone(),
        complete: true,
        why: question.why,
        moment: Moment::BeforeItRan,
    };
    let gone = CancellationToken::new();
    gone.cancel();
    soon(Arc::clone(&desk).ask((doubt, gone))).await;
    assert_eq!(scene.broker.approvals().borrow().len(), 1);
    let outcome = desk.requests.wait_for((id, ended, None)).await;
    assert!(matches!(outcome, Some(Outcome::Failed { .. })));
    call.abort();
}

#[tokio::test]
async fn a_question_stays_when_its_caller_leaves() {
    let scene = Scene::with(ASK).await;
    let call = scene.start("change orders");
    let question = scene.question().await;
    call.abort();
    assert!(soon(call).await.unwrap_err().is_cancelled());
    scene.decide((&question, Verdict::RunOnce)).await.unwrap();
    let request = question.request.id;
    soon(scene.result(request)).await.unwrap().done();
}

#[tokio::test(start_paused = true)]
async fn a_long_run_goes_on_after_the_first_answer() {
    let scene = Scene::with(ALLOW).await;
    let mut slow = scene.request("read orders\nwait");
    slow.limits.time = Duration::from_mins(4);
    let outcome = scene.client().submit(slow).await.unwrap();
    let Outcome::Running { request } = outcome else {
        panic!("not running: {outcome:?}")
    };
    scene.goes_on();
    scene.result(request).await.unwrap().done();
}

#[tokio::test(start_paused = true)]
async fn an_approval_that_is_too_late_is_too_late_whatever_runs() {
    let scene = Scene::with(ASK).await;
    let mut waiting = scene.broker.approvals();
    for count in 1..=5 {
        drop(scene.start("change orders\nwait"));
        drop(
            soon(waiting.wait_for(|all| all.len() == count))
                .await
                .unwrap(),
        );
    }
    let questions = waiting.borrow().clone();
    for question in &questions[..4] {
        scene.decide((question, Verdict::RunOnce)).await.unwrap();
    }
    scene.world.clock.sleep(Duration::from_mins(10));
    let late = scene.decide((&questions[4], Verdict::RunOnce)).await;
    assert!(matches!(late, Err(DecideError::NotWaiting)), "{late:?}");
}

#[tokio::test(start_paused = true)]
async fn what_runs_stops_when_its_agent_disconnects() {
    let scene = Scene::with(ALLOW).await;
    let mut slow = scene.request("change orders\nwait\nchange carts");
    slow.limits.time = Duration::from_mins(5);
    let outcome = scene.client().submit(slow).await.unwrap();
    let Outcome::Running { request } = outcome else {
        panic!("not running: {outcome:?}")
    };
    scene.disconnect_everyone();
    let outcome = soon(scene.broker.finished(request)).await.unwrap();
    let Outcome::Failed { error, changes } = outcome else {
        panic!("not failed: {outcome:?}")
    };
    assert!(matches!(error, Failure::Running(EngineError::Cancelled)));
    assert_eq!(changes.listed.len(), 1);
    assert_eq!(scene.database.sent(), ["change orders"]);
}

#[tokio::test]
async fn what_the_person_approved_goes_on_without_its_agent() {
    let scene = Scene::with(ASK).await;
    let call = scene.start("change orders\nwait\nchange carts");
    let question = scene.question().await;
    scene.decide((&question, Verdict::RunOnce)).await.unwrap();
    scene.sees(&["change orders"]).await;
    call.abort();
    soon(call).await.unwrap_err();
    scene.disconnect_everyone();
    scene.goes_on();
    let outcome = soon(scene.broker.finished(question.request.id)).await;
    outcome.unwrap().done();
}

/// Otherwise the saved data stays open for ten minutes after the last window is gone.
#[tokio::test]
async fn an_old_result_does_not_keep_the_broker() {
    let scene = Scene::with(ASK).await;
    let call = scene.start("change orders");
    let question = scene.question().await;
    let reject = Verdict::Reject { note: None };
    scene.decide((&question, reject)).await.unwrap();
    soon(call).await.unwrap().unwrap();
    assert!(scene.broker.finished(question.request.id).await.is_some());
    let desk = Arc::downgrade(&scene.broker.desk);
    scene.disconnect_everyone();
    drop(scene);
    eventually(|| desk.upgrade().is_none()).await;
}

#[tokio::test(start_paused = true)]
async fn a_run_that_ignores_its_end_does_not_keep_its_place() {
    let scene = Scene::with(ALLOW).await;
    let mut deaf = scene.request("deaf");
    deaf.limits.time = Duration::from_mins(5);
    let outcome = scene.client().submit(deaf).await.unwrap();
    let Outcome::Running { request } = outcome else {
        panic!("not running: {outcome:?}")
    };
    let left = scene.world.elapsed();
    scene.disconnect_everyone();
    scene.broker.finished(request).await.unwrap();
    assert_eq!(scene.world.elapsed() - left, Duration::from_secs(10));
}

#[tokio::test(start_paused = true)]
async fn an_agent_that_leaves_during_the_check_sends_nothing() {
    let scene = Scene::with(ALLOW).await;
    let mut request = scene.request("read orders\nwait\nread carts");
    request.limits.time = Duration::from_mins(5);
    let outcome = scene.client().submit(request).await.unwrap();
    let Outcome::Running { request } = outcome else {
        panic!("not running: {outcome:?}")
    };
    let clients = std::mem::take(&mut *scene.clients.lock().unwrap());
    // After the access was read, and before the operation is let through.
    scene.at_next_look(move || async move { drop(clients) });
    scene.goes_on();
    // Not through the broker, which would look at the clock first.
    let requests = &scene.broker.desk.requests;
    requests.wait((request, None)).await.unwrap();
    assert_eq!(scene.database.sent(), ["read orders"]);
}
