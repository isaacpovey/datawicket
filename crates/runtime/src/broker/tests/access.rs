//! What happens to a run when the access it started with is taken away.

use datawicket_access::Reason;
use datawicket_core::{
    connection::{Connection, Environment},
    operation::Risk,
};
use datawicket_store::{Agent, NewGrant};
use time::OffsetDateTime;

use super::scene::{ALLOW, ASK, CAREFUL, READ_ONLY, Scene, caller, unverified};
use crate::{
    broker::{
        AgentAccess, Broker, BrokerError, BrokerSetup, Changes, DenyReason, Outcome, StoppedRun,
        Verdict,
    },
    connections::tests::world::{eventually, soon},
};

enum Taken {
    Removed,
    Blocked,
    Hidden,
    Paused,
    Lowered,
}

impl Taken {
    async fn from(&self, scene: &Scene) {
        let agent = scene.agent.clone();
        match self {
            Self::Removed => scene.agents().delete(agent.id).await.unwrap(),
            Self::Blocked => {
                let blocked = true;
                scene.save_agent(&Agent { blocked, ..agent }).await;
            }
            Self::Hidden => {
                let connections = [].into();
                let agent = Agent {
                    connections,
                    ..agent
                };
                scene.save_agent(&agent).await;
            }
            Self::Paused => {
                let paused = AgentAccess::Paused;
                scene.broker.set_agent_access(paused).await.unwrap();
            }
            Self::Lowered => scene.set_levels(READ_ONLY).await,
        }
    }

    fn reason(&self) -> DenyReason {
        match self {
            Self::Removed => DenyReason::AgentRemoved,
            Self::Blocked => DenyReason::AgentBlocked,
            Self::Hidden => DenyReason::Rule(Reason::ConnectionHidden),
            Self::Paused => DenyReason::Paused,
            Self::Lowered => DenyReason::Rule(Reason::ConnectionLevel(Risk::Change)),
        }
    }
}

const ALL: [Taken; 5] = [
    Taken::Removed,
    Taken::Blocked,
    Taken::Hidden,
    Taken::Paused,
    Taken::Lowered,
];

#[tokio::test]
async fn taking_access_away_stops_what_runs() {
    for taken in ALL {
        let scene = Scene::with(ALLOW).await;
        let call = scene.start("change orders\nwait\nchange carts");
        scene.sees(&["change orders"]).await;
        taken.from(&scene).await;
        let outcome = soon(call).await.unwrap().unwrap();
        let Outcome::Denied { reason, changes } = outcome else {
            panic!("not denied: {outcome:?}")
        };
        assert_eq!(reason, taken.reason());
        assert_eq!((changes.listed.len(), changes.run), (1, StoppedRun::Over));
        assert_eq!(scene.database.sent(), ["change orders"]);
    }
}

async fn halted_as((halt, source): (&str, &str)) -> (&'static str, Changes) {
    let scene = Scene::with(ALLOW).await;
    let call = scene.start(source);
    scene.sees(&["change orders"]).await;
    scene.settles().await;
    match halt {
        "denied" => Taken::Paused.from(&scene).await,
        "needs approval" => scene.set_levels(ASK).await,
        _ => {
            let changed = Connection {
                environment: Environment::Staging,
                ..scene.connection.clone()
            };
            scene.world.saved().update(changed).await.unwrap();
        }
    }
    match call.await.unwrap().unwrap() {
        Outcome::Denied { changes, .. } => ("denied", changes),
        Outcome::StoppedPartWay { changes, .. } => ("needs approval", changes),
        Outcome::Failed { changes, .. } => ("failed", changes),
        Outcome::Done(_)
        | Outcome::Pending { .. }
        | Outcome::Running { .. }
        | Outcome::Rejected { .. }
        | Outcome::Expired { .. } => panic!("not stopped"),
    }
}

#[tokio::test(start_paused = true)]
async fn access_that_goes_away_from_a_run_that_does_not_stop() {
    for halt in ["denied", "needs approval", "failed"] {
        for source in ["slow change orders", "unanswered change orders"] {
            let (ended_as, changes) = halted_as((halt, source)).await;
            assert_eq!((ended_as, changes.run), (halt, StoppedRun::MayGoOn));
            assert_eq!(changes.listed.len(), 1);
        }
    }
}

#[tokio::test]
async fn an_approval_does_not_outlast_the_access() {
    for taken in ALL {
        let scene = Scene::with(ASK).await;
        let call = scene.start("change orders\nwait\nchange carts");
        let question = scene.question().await;
        scene.decide((&question, Verdict::RunOnce)).await.unwrap();
        scene.sees(&["change orders"]).await;
        taken.from(&scene).await;
        let outcome = soon(call).await.unwrap().unwrap();
        assert!(matches!(outcome, Outcome::Denied { reason, .. } if reason == taken.reason()));
        assert_eq!(scene.database.sent(), ["change orders"]);
    }
}

#[tokio::test]
async fn a_script_that_ignores_a_refusal_gets_nowhere() {
    let scene = Scene::with(CAREFUL).await;
    let call = scene.start("read a\nstubborn change b\nread c");
    scene.question().await;
    assert_eq!(scene.database.sent(), ["read a"]);
    call.abort();
}

#[tokio::test]
async fn an_operation_is_judged_by_what_is_saved_when_it_is_sent() {
    let scene = Scene::with(ALLOW).await;
    let call = scene.start("read orders\nwait\nchange orders");
    scene.sees(&["read orders"]).await;
    // Nothing it did so far is affected, so it is not stopped until it goes on.
    scene.set_levels(READ_ONLY).await;
    scene.goes_on();
    let outcome = soon(call).await.unwrap().unwrap();
    assert!(matches!(
        outcome,
        Outcome::Denied {
            reason: DenyReason::Rule(Reason::ConnectionLevel(Risk::Change)),
            ..
        }
    ));
    assert_eq!(scene.database.sent(), ["read orders"]);
}

#[tokio::test(start_paused = true)]
async fn access_that_goes_away_during_the_check_counts() {
    let scene = Scene::with(ALLOW).await;
    let call = scene.start("read orders\nwait\nread carts");
    scene.sees(&["read orders"]).await;
    let (agents, agent) = (scene.agents(), scene.agent.id);
    scene.settles().await;
    // Between reading the access and letting the operation through.
    scene.at_next_look(move || async move { agents.delete(agent).await.unwrap() });
    scene.goes_on();
    let outcome = soon(call).await.unwrap().unwrap();
    assert!(matches!(
        outcome,
        Outcome::Denied {
            reason: DenyReason::AgentRemoved,
            ..
        }
    ));
    assert_eq!(scene.database.sent(), ["read orders"]);
}

#[tokio::test]
async fn stopping_temporary_access_stops_a_change() {
    let scene = Scene::with(ASK).await;
    let (agent, connection) = (scene.agent.id, scene.connection.id);
    let grant = NewGrant {
        agent,
        connection: scene.connection.clone(),
        up_to: Risk::Change,
        until: OffsetDateTime::UNIX_EPOCH + time::Duration::hours(1),
    };
    scene.agents().save_temporary_grant(grant).await.unwrap();
    let call = scene.start("change orders\nwait");
    scene.sees(&["change orders"]).await;
    let id = datawicket_store::GrantId { agent, connection };
    scene.agents().delete_temporary_grant(id).await.unwrap();
    let outcome = soon(call).await.unwrap().unwrap();
    assert!(matches!(outcome, Outcome::StoppedPartWay { .. }));
}

#[tokio::test]
async fn whoever_pauses_has_to_allow_changes_again() {
    let scene = Scene::with(ASK).await;
    let grant = || NewGrant {
        agent: scene.agent.id,
        connection: scene.connection.clone(),
        up_to: Risk::Change,
        until: OffsetDateTime::UNIX_EPOCH + time::Duration::hours(1),
    };
    for access in [AgentAccess::Paused, AgentAccess::On] {
        // One given just before the pause is saved during it.
        scene.agents().save_temporary_grant(grant()).await.unwrap();
        scene.broker.set_agent_access(access).await.unwrap();
        assert!(
            scene
                .agents()
                .load_temporary_grants()
                .await
                .unwrap()
                .is_empty()
        );
    }
    let call = scene.start("change orders");
    scene.question().await;
    call.abort();
}

#[tokio::test(start_paused = true)]
async fn nothing_runs_when_the_access_cannot_be_read() {
    let scene = Scene::with(ALLOW).await;
    let call = scene.start("read orders\nwait\nread carts");
    scene.sees(&["read orders"]).await;
    scene.settles().await;
    scene.world.execute("drop table temporary_grants");
    scene.goes_on();
    let outcome = soon(call).await.unwrap().unwrap();
    assert!(matches!(outcome, Outcome::Failed { .. }));
    assert_eq!(scene.database.sent(), ["read orders"]);
}

#[tokio::test]
async fn changed_levels_fall_back_to_asking() {
    let scene = Scene::with(ALLOW).await;
    let lowered = "update access_levels set high = '\"allow\"', read = 'allow'";
    scene.world.execute(lowered);
    let call = scene.start("read orders");
    scene.question().await;
    call.abort();
    let outcome = scene.outcome("high orders").await;
    assert!(matches!(outcome, Outcome::Denied { .. }));
}

#[tokio::test]
async fn a_pause_lasts_until_it_is_ended() {
    let scene = Scene::with(ALLOW).await;
    let paused = scene.broker.set_agent_access(AgentAccess::Paused);
    paused.await.unwrap();
    let broker = Broker::new(BrokerSetup {
        connections: scene.world.connections.clone(),
        store: scene.restarted().await,
        clock: scene.clock.clone(),
    });
    let client = broker.client(caller(&scene.agent.identity));
    let refused = client.submit(scene.request("read orders")).await;
    assert!(matches!(refused, Err(BrokerError::Paused)));
    broker.set_agent_access(AgentAccess::On).await.unwrap();
    let outcome = client.submit(scene.request("read orders")).await;
    outcome.unwrap().done();
}

#[tokio::test]
async fn paused_and_blocked_agents_are_refused_at_once() {
    let scene = Scene::with(ALLOW).await;
    let paused = AgentAccess::Paused;
    scene.broker.set_agent_access(paused).await.unwrap();
    let refused = scene.submit("read orders").await;
    assert!(matches!(refused, Err(BrokerError::Paused)));
    assert_eq!(scene.broker.agent_access().await.unwrap(), paused);
    let on = AgentAccess::On;
    scene.broker.set_agent_access(on).await.unwrap();
    scene.outcome("read orders").await.done();

    Taken::Blocked.from(&scene).await;
    let refused = scene.submit("read orders").await;
    assert!(matches!(refused, Err(BrokerError::Blocked)));
    assert!(scene.broker.consent().borrow().is_none());
    assert_eq!(scene.database.runs().len(), 1);
}

#[tokio::test]
async fn an_agent_removed_while_it_connects_runs_nothing() {
    let scene = Scene::with(ALLOW).await;
    scene.database.answers.send_replace(false);
    let call = scene.start("read orders");
    eventually(|| scene.database.answers.receiver_count() > 0).await;
    Taken::Removed.from(&scene).await;
    scene.database.answers.send_replace(true);
    let outcome = soon(call).await.unwrap().unwrap();
    assert!(matches!(
        outcome,
        Outcome::Denied {
            reason: DenyReason::AgentRemoved,
            ..
        }
    ));
    assert!(scene.database.runs().is_empty());
}

#[tokio::test(start_paused = true)]
async fn an_agent_removed_while_the_person_approves_runs_nothing() {
    let scene = Scene::with(ASK).await;
    let call = scene.start("change orders");
    let question = scene.question().await;
    let (agents, agent) = (scene.agents(), scene.agent.id);
    scene.settles().await;
    scene.at_next_look(move || async move { agents.delete(agent).await.unwrap() });
    scene.decide((&question, Verdict::RunOnce)).await.unwrap();
    let outcome = soon(call).await.unwrap().unwrap();
    assert!(matches!(
        outcome,
        Outcome::Denied {
            reason: DenyReason::AgentRemoved,
            ..
        }
    ));
    assert!(scene.database.runs().is_empty());
}

#[tokio::test]
async fn a_level_lowered_while_it_connects_counts() {
    let scene = Scene::with(ALLOW).await;
    scene.database.answers.send_replace(false);
    let call = scene.start("change orders");
    eventually(|| scene.database.answers.receiver_count() > 0).await;
    scene.set_levels(ASK).await;
    scene.database.answers.send_replace(true);
    scene.question().await;
    assert!(scene.database.runs().is_empty());
    call.abort();
}

#[tokio::test]
async fn a_hidden_connection_is_not_even_opened() {
    let scene = Scene::with(ALLOW).await;
    Taken::Hidden.from(&scene).await;
    let outcome = scene.outcome("read orders").await;
    assert!(matches!(
        outcome,
        Outcome::Denied {
            reason: DenyReason::Rule(Reason::ConnectionHidden),
            ..
        }
    ));
    assert!(scene.database.connected_to.lock().unwrap().is_empty());
}

#[tokio::test]
async fn an_unverified_agent_whose_file_changes_is_unknown() {
    let mut scene = Scene::with(ALLOW).await;
    scene.agent.identity = unverified(1);
    scene.save_agent(&scene.agent).await;
    scene.outcome("read orders").await.done();

    scene.agent.identity = unverified(2);
    let call = scene.start("read orders");
    let mut consent = scene.broker.consent();
    let shown = soon(consent.wait_for(Option::is_some)).await.unwrap();
    assert_eq!(shown.as_ref().unwrap().caller.identity, unverified(2));
    drop(shown);
    assert_eq!(scene.database.runs().len(), 1);
    call.abort();
}
