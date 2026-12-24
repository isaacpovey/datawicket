use std::{sync::mpsc, thread, time::Duration};

use tokio::time::{Instant, advance};

use crate::{
    broker::{
        AgentFailure, AgentRequest, BrokerError, Outcome, Verdict,
        tests::scene::{ALLOW, ASK, Scene},
    },
    mcp::asking::Asking,
};

fn is_too_late<T>(answer: &Result<T, BrokerError>) -> bool {
    matches!(answer, Err(BrokerError::Failed(AgentFailure::TimedOut(_))))
}

/// Nobody would hear what became of it. Looking up who the agent is can take a while too.
#[tokio::test]
async fn a_query_is_not_sent_when_no_time_is_left() {
    let scene = Scene::with(ALLOW).await;
    let client = scene.client();
    let limit = Duration::from_millis(200);
    let asking = Asking::starts_now(&client).for_at_most(limit);
    scene.at_next_look(move || async move { thread::sleep(limit) });
    let request = AgentRequest {
        answer_by: asking.answer_by,
        ..scene.request("change orders")
    };
    assert!(is_too_late(&asking.submit(request).await));
    assert!(scene.database.runs().is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_result_that_is_there_when_the_time_ends_is_given() {
    let scene = Scene::with(ASK).await;
    let id = scene.pending("read orders").await;
    let client = scene.client();
    let asking = Asking::starts_now(&client);
    let question = scene.question().await;
    scene.decide((&question, Verdict::RunOnce)).await.unwrap();
    scene.settles().await;
    advance(Duration::from_secs(50)).await;
    let result = asking.result(id).await;
    assert!(matches!(result, Ok(Outcome::Done(_))), "{result:?}");
}

#[tokio::test]
async fn work_that_takes_too_long_is_not_waited_for() {
    let scene = Scene::with(ALLOW).await;
    let client = scene.client();
    let asking = Asking::starts_now(&client).for_at_most(Duration::from_millis(1));
    let (goes_on, wait) = mpsc::channel::<()>();
    let late = asking.works_out(move || wait.recv()).await;
    assert!(is_too_late(&late));
    drop(goes_on);
    // Less time than the call has, but never more.
    let more = asking.for_at_most(Duration::from_hours(1)).answer_by;
    assert!(more <= Instant::now());
}
