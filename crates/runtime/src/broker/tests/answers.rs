use std::{sync::Arc, time::Duration};

use datawicket_access::{Effect, Levels, Reason};
use datawicket_core::operation::Risk;
use datawicket_store::ApprovalDecision;
use tokio::time::sleep;

use super::scene::{ALLOW, ASK, CAREFUL, READ_ONLY, Scene, soon_enough};
use crate::{
    broker::{
        AgentAccess, Answer, Broker, BrokerSetup, DecideError, DenyReason, Moment, Outcome,
        PendingApproval, Verdict, WhyAsked,
    },
    connections::{
        Clock,
        tests::world::{eventually, soon},
    },
};

const RUN: Verdict = Verdict::RunOnce;

#[tokio::test]
async fn what_runs_is_what_was_asked() {
    let scene = Scene::with(ASK).await;
    let call = scene.start("read orders\nchange orders");
    let question = scene.question().await;
    assert_eq!(question.request.source, "read orders\nchange orders");
    assert_eq!(question.request.connection, scene.connection);
    assert_eq!(question.request.agent, scene.agent.id);
    assert_eq!(question.operations.len(), 2);
    assert_eq!(question.risk, Risk::Change);

    // The same agent sends something else in the meantime.
    let other = scene.start("high orders");
    let mut waiting = scene.broker.approvals();
    drop(soon(waiting.wait_for(|all| all.len() == 2)).await.unwrap());
    scene.decide((&question, RUN)).await.unwrap();
    soon(call).await.unwrap().unwrap().done();
    let [run] = &scene.database.runs()[..] else {
        panic!("not one run")
    };
    assert_eq!(run.source, question.request.source);
    assert!(!run.read_only);
    assert!(!other.is_finished());

    let approvals = scene.approvals().await;
    assert_eq!(approvals.len(), 1);
    assert_eq!(approvals[0].source, question.request.source);
    assert_eq!(approvals[0].decision, ApprovalDecision::Approved);
}

#[tokio::test]
async fn an_approved_read_is_still_read_only() {
    let scene = Scene::with(ASK).await;
    let call = scene.start("read orders");
    let question = scene.question().await;
    scene.decide((&question, RUN)).await.unwrap();
    soon(call).await.unwrap().unwrap().done();
    assert!(scene.database.runs()[0].read_only);
}

#[tokio::test]
async fn approving_twice_runs_once() {
    let scene = Scene::with(ASK).await;
    let call = scene.start("change orders\nwait");
    let question = scene.question().await;
    let (one, other) = tokio::join!(
        scene.decide((&question, RUN)),
        scene.decide((&question, RUN)),
    );
    assert!(one.is_ok() != other.is_ok());
    let refused = one.and(other);
    assert!(matches!(refused, Err(DecideError::NotWaiting)));
    scene.sees(&["change orders"]).await;
    scene.decide((&question, RUN)).await.unwrap_err();
    scene.goes_on();
    soon(call).await.unwrap().unwrap().done();
    scene.decide((&question, RUN)).await.unwrap_err();
    assert_eq!(scene.database.sent(), ["change orders"]);
    assert_eq!(scene.approvals().await.len(), 1);
}

#[tokio::test]
async fn the_same_source_twice_needs_two_approvals() {
    let scene = Scene::with(ASK).await;
    let calls = [scene.start("change orders"), scene.start("change orders")];
    let mut waiting = scene.broker.approvals();
    drop(soon(waiting.wait_for(|all| all.len() == 2)).await.unwrap());
    let question = scene.question().await;
    scene.decide((&question, RUN)).await.unwrap();
    eventually(|| calls.iter().any(tokio::task::JoinHandle::is_finished)).await;
    assert_eq!(scene.database.sent(), ["change orders"]);
    assert_eq!(scene.broker.approvals().borrow().len(), 1);
}

#[tokio::test]
async fn an_answer_goes_to_its_own_question() {
    let scene = Scene::with(ASK).await;
    let mut waiting = scene.broker.approvals();
    drop(scene.start("change orders"));
    drop(soon(waiting.wait_for(|all| all.len() == 1)).await.unwrap());
    let call = scene.start("change carts");
    drop(soon(waiting.wait_for(|all| all.len() == 2)).await.unwrap());
    let second = Arc::clone(&waiting.borrow()[1]);
    scene.decide((&second, RUN)).await.unwrap();
    soon(call).await.unwrap().unwrap().done();
    assert_eq!(scene.database.sent(), ["change carts"]);
}

#[tokio::test]
async fn reaching_further_than_approved_is_a_new_question() {
    let scene = Scene::with(CAREFUL).await;
    let call = scene.start("read orders\nsurprise change orders");
    let first = scene.question().await;
    let reason = Reason::ConnectionLevel(Risk::Change);
    assert_eq!(first.why, WhyAsked::Rule(reason));
    let sources: Vec<_> = first
        .operations
        .iter()
        .map(|it| &it.operation.source)
        .collect();
    assert_eq!(sources, ["read orders", "change orders"]);
    scene.decide((&first, RUN)).await.unwrap();
    let result = soon(call).await.unwrap().unwrap().done();
    assert_eq!(result.changes.listed.len(), 1);
    let sent = ["read orders", "read orders", "change orders"];
    assert_eq!(scene.database.sent(), sent);
}

#[tokio::test]
async fn a_read_that_turns_out_to_change_data_is_asked_about() {
    let scene = Scene::with(ALLOW).await;
    let call = scene.start("read orders\nsurprise change orders");
    let question = scene.question().await;
    assert_eq!(question.why, WhyAsked::MoreThanItSeemed);
    assert_eq!(question.moment, Moment::WhileItRan { needed: 1 });
    assert_eq!(question.risk, Risk::Change);
    assert_eq!(scene.database.sent(), ["read orders"]);
    call.abort();
}

#[tokio::test]
async fn an_old_answer_does_not_approve_the_next_question() {
    let scene = Scene::with(ASK).await;
    let call = scene.start("read orders\nsurprise high orders");
    let first = scene.question().await;
    assert_eq!(first.risk, Risk::Read);
    scene.decide((&first, RUN)).await.unwrap();
    let mut waiting = scene.broker.approvals();
    let is_next = |all: &Vec<Arc<PendingApproval>>| {
        all.first().is_some_and(|question| question.id != first.id)
    };
    drop(soon(waiting.wait_for(is_next)).await.unwrap());
    let second = scene.question().await;
    assert_eq!(second.risk, Risk::High);
    assert_eq!(second.request.id, first.request.id);
    scene.decide((&first, RUN)).await.unwrap_err();
    assert_eq!(scene.database.sent(), ["read orders"]);
    scene.decide((&second, RUN)).await.unwrap();
    soon(call).await.unwrap().unwrap().done();
    assert_eq!(scene.approvals().await.len(), 2);
}

/// Whoever follows the request can have seen only the first question.
#[tokio::test(start_paused = true)]
async fn an_ending_says_that_reads_came_before_it() {
    for verdict in [Some(Verdict::Reject { note: None }), None] {
        let scene = Scene::with(ASK).await;
        let _call = scene.start("read orders\nsurprise high orders");
        let first = scene.question().await;
        scene.decide((&first, RUN)).await.unwrap();
        let mut waiting = scene.broker.approvals();
        let is_next = |all: &Vec<Arc<PendingApproval>>| {
            all.first().is_some_and(|question| question.id != first.id)
        };
        let second = Arc::clone(&waiting.wait_for(is_next).await.unwrap()[0]);
        if let Some(verdict) = verdict {
            scene.decide((&second, verdict)).await.unwrap();
        }
        let ended = scene.broker.finished(first.request.id).await.unwrap();
        let (Outcome::Rejected { asked, .. } | Outcome::Expired { asked }) = ended else {
            panic!("{ended:?}");
        };
        assert_eq!(asked, second.moment);
        assert!(matches!(asked, Moment::WhileItRan { .. }));
    }
}

#[tokio::test(start_paused = true)]
async fn an_hour_of_changes_ends() {
    let scene = Scene::with(ASK).await;
    let call = scene.start("change orders");
    let question = scene.question().await;
    let hour = Verdict::AllowChangesForAnHour;
    scene.decide((&question, hour)).await.unwrap();
    call.await.unwrap().unwrap().done();
    let decision = scene.approvals().await[0].decision;
    assert_eq!(decision, ApprovalDecision::ApprovedForAnHour);
    sleep(Duration::from_mins(59)).await;
    scene.outcome("change carts").await.done();
    let high = scene.start("high carts");
    let question = scene.question().await;
    scene
        .decide((&question, Verdict::Reject { note: None }))
        .await
        .unwrap();
    high.await.unwrap().unwrap();
    sleep(Duration::from_mins(1)).await;
    scene.pending("change carts").await;
}

#[tokio::test(start_paused = true)]
async fn nothing_runs_when_the_approval_cannot_be_written_down() {
    for approve in [RUN, Verdict::AllowChangesForAnHour] {
        let scene = Scene::with(ASK).await;
        let call = scene.start("change orders");
        let question = scene.question().await;
        scene.settles().await;
        scene.world.execute("drop table approvals");
        let decided = scene.decide((&question, approve)).await;
        assert!(matches!(decided, Err(DecideError::Store(_))));
        let outcome = soon(call).await.unwrap().unwrap();
        assert!(matches!(outcome, Outcome::Failed { .. }));
        assert!(scene.database.runs().is_empty());
    }
}

#[tokio::test(start_paused = true)]
async fn an_hour_that_cannot_be_saved_runs_nothing() {
    let scene = Scene::with(ASK).await;
    let call = scene.start("change orders");
    let question = scene.question().await;
    scene.settles().await;
    scene.world.execute("drop table temporary_grants");
    let hour = Verdict::AllowChangesForAnHour;
    let decided = scene.decide((&question, hour)).await;
    assert!(matches!(decided, Err(DecideError::Store(_))));
    let outcome = soon(call).await.unwrap().unwrap();
    assert!(matches!(outcome, Outcome::Failed { .. }));
    assert!(scene.database.runs().is_empty());
}

#[tokio::test]
async fn pausing_refuses_approvals_and_withdraws_questions() {
    let scene = Scene::with(ASK).await;
    let call = scene.start("change orders");
    let question = scene.question().await;
    scene
        .broker
        .set_agent_access(AgentAccess::Paused)
        .await
        .unwrap();
    scene.decide((&question, RUN)).await.unwrap_err();
    let outcome = soon(call).await.unwrap().unwrap();
    assert!(matches!(
        outcome,
        Outcome::Denied {
            reason: DenyReason::Paused,
            ..
        }
    ));
    assert!(scene.broker.approvals().borrow().is_empty());
}

#[tokio::test(start_paused = true)]
async fn an_approval_during_a_pause_is_not_written_down() {
    let scene = Scene::with(ASK).await;
    let call = scene.start("change orders");
    let question = scene.question().await;
    scene.settles().await;
    // Nothing tells the first broker, so the question is still open.
    let unheard = Broker::new(BrokerSetup {
        connections: scene.world.connections.clone(),
        store: scene.restarted().await,
        clock: scene.clock.clone(),
    });
    let paused = unheard.set_agent_access(AgentAccess::Paused);
    paused.await.unwrap();
    let decided = scene.decide((&question, RUN)).await;
    assert!(matches!(decided, Err(DecideError::Paused)));
    assert!(scene.approvals().await.is_empty());
    call.abort();
}

#[tokio::test(start_paused = true)]
async fn a_question_is_not_answered_and_withdrawn() {
    let scene = Scene::with(ASK).await;
    let call = scene.start("change orders");
    let question = scene.question().await;
    let broker = scene.broker.clone();
    let answer = Answer {
        question: question.id,
        verdict: Verdict::Reject { note: None },
    };
    scene.settles().await;
    // While the broker finds out that it is denied now.
    scene.at_next_look(move || async move { broker.decide(answer).await.unwrap() });
    scene.set_levels(READ_ONLY).await;
    let outcome = soon(call).await.unwrap().unwrap();
    assert!(matches!(outcome, Outcome::Rejected { .. }));
    scene.settles().await;
    let decisions: Vec<_> = scene
        .approvals()
        .await
        .iter()
        .map(|it| it.decision)
        .collect();
    assert_eq!(decisions, [ApprovalDecision::Rejected]);
}

#[tokio::test]
async fn a_withdrawal_that_comes_after_the_answer_changes_nothing() {
    let scene = Scene::with(ASK).await;
    let call = scene.start("change orders\nwait");
    let question = scene.question().await;
    scene.decide((&question, RUN)).await.unwrap();
    scene.sees(&["change orders"]).await;
    let late = (
        &*question,
        Outcome::Expired {
            asked: question.moment,
        },
    );
    scene.broker.desk.take_back(late).await;
    scene.goes_on();
    soon(call).await.unwrap().unwrap().done();
}

fn sources(question: &PendingApproval) -> Vec<&str> {
    let operations = question.operations.iter();
    operations
        .map(|asked| asked.operation.source.as_str())
        .collect()
}

#[tokio::test]
async fn what_needs_approval_is_shown_even_when_it_is_not_the_riskiest() {
    let changes_run = Levels {
        read: Effect::Ask,
        ..ALLOW
    };
    let scene = Scene::with(changes_run).await;
    let call = scene.start("surprise read b\nchange a");
    let question = scene.question().await;
    assert_eq!(sources(&question), ["change a", "read b"]);
    call.abort();
}

#[tokio::test]
async fn what_was_known_already_is_shown_once() {
    let scene = Scene::with(ALLOW).await;
    let call = scene.start("read a\nwait");
    scene.sees(&["read a"]).await;
    scene.set_levels(ASK).await;
    assert_eq!(sources(&*scene.question().await), ["read a"]);
    call.abort();
}

#[tokio::test(start_paused = true)]
async fn restarting_forgets_requests_and_grants_but_not_agents() {
    let scene = Scene::with(ASK).await;
    let call = scene.start("change orders");
    let question = scene.question().await;
    let hour = Verdict::AllowChangesForAnHour;
    scene.decide((&question, hour)).await.unwrap();
    call.await.unwrap().unwrap().done();
    let request = scene.pending("high orders").await;

    let restarted = scene.restarted().await;
    let clock: Arc<dyn Clock> = scene.world.clock.clone();
    let broker = Broker::new(BrokerSetup {
        connections: scene.world.connections.clone(),
        store: restarted,
        clock,
    });
    assert!(broker.approvals().borrow().is_empty());
    let client = broker.client(super::scene::caller(&scene.agent.identity));
    client.result((request, soon_enough())).await.unwrap_err();
    // Known, without a connect sheet, and asked about changes again.
    let outcome = client.submit(scene.request("change orders")).await.unwrap();
    assert!(matches!(outcome, Outcome::Pending { .. }));
    assert_eq!(scene.database.sent(), ["change orders"]);
}

#[tokio::test]
async fn the_person_sees_the_result_after_the_agent_has_it() {
    let scene = Scene::with(ASK).await;
    let call = scene.start("change orders");
    let question = scene.question().await;
    scene.decide((&question, RUN)).await.unwrap();
    soon(call).await.unwrap().unwrap().done();
    let result = scene.broker.finished(question.request.id).await;
    result.unwrap().done();
}

#[tokio::test]
async fn a_denial_set_meanwhile_beats_the_approval() {
    let scene = Scene::with(ASK).await;
    let call = scene.start("change orders");
    scene.question().await;
    let levels = Levels {
        change: Effect::Deny,
        ..ALLOW
    };
    scene.set_levels(levels).await;
    let outcome = soon(call).await.unwrap().unwrap();
    assert!(matches!(outcome, Outcome::Denied { .. }));
    assert!(scene.broker.approvals().borrow().is_empty());
}
