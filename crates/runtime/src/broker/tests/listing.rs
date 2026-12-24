use std::{iter, time::Duration};

use datawicket_access::Reason;
use datawicket_core::{
    catalog::{CatalogObject, ObjectDetail},
    connection::RequestId,
    engine::EngineError,
};
use datawicket_store::{Agent, Area};

use super::{
    database::operation,
    scene::{ALLOW, ASK, Scene},
};
use crate::{
    broker::{AgentFailure, BrokerError, DenyReason, ObjectOf},
    connections::tests::world::{direct, eventually, soon},
};

impl Scene {
    async fn catalog(&self) -> Result<Vec<CatalogObject>, BrokerError> {
        self.client().catalog(self.connection.id).await
    }

    async fn describe(&self) -> Result<ObjectDetail, BrokerError> {
        let object = operation("read orders").objects.remove(0);
        let of = ObjectOf {
            connection: self.connection.id,
            object,
        };
        self.client().describe(of).await
    }

    fn looked_up(&self) -> usize {
        *self.database.looked_up.lock().unwrap()
    }
}

#[tokio::test]
async fn an_agent_that_may_read_can_look_around() {
    let scene = Scene::with(ALLOW).await;
    assert_eq!(scene.catalog().await.unwrap().len(), 1);
    scene.describe().await.unwrap();
}

#[tokio::test]
async fn looking_around_needs_read() {
    let scene = Scene::with(ASK).await;
    let refused = scene.catalog().await;
    assert!(matches!(refused, Err(BrokerError::NeedsApproval)));
    let refused = scene.describe().await;
    assert!(matches!(refused, Err(BrokerError::NeedsApproval)));

    let hidden = Agent {
        connections: [].into(),
        ..scene.agent.clone()
    };
    scene.save_agent(&hidden).await;
    scene.set_levels(ALLOW).await;
    let refused = scene.catalog().await;
    let reason = DenyReason::Rule(Reason::ConnectionHidden);
    assert!(matches!(refused, Err(BrokerError::Denied(why)) if why == reason));
    assert_eq!(scene.looked_up(), 0);
    assert!(scene.database.connected_to.lock().unwrap().is_empty());
}

/// An engine connects again whenever it needs to.
#[tokio::test]
async fn a_later_connection_that_is_refused_tells_nothing() {
    let scene = Scene::with(ALLOW).await;
    scene.catalog().await.unwrap();
    let refusals = [
        ("28000", AgentFailure::CannotConnect),
        ("42501", AgentFailure::CannotConnect),
        ("42P01", said_by_the_server("42P01")),
        ("NamespaceNotFound", said_by_the_server("NamespaceNotFound")),
    ];
    for (code, expected) in refusals {
        *scene.database.refusal.lock().unwrap() = Some(EngineError::Query {
            message: "about shop".to_owned(),
            code: Some(code.to_owned()),
            position: None,
        });
        for refused in [scene.catalog().await.err(), scene.describe().await.err()] {
            assert!(
                matches!(&refused, Some(BrokerError::Failed(why)) if *why == expected),
                "{refused:?}"
            );
        }
    }
}

fn said_by_the_server(code: &str) -> AgentFailure {
    AgentFailure::Statement {
        message: "about shop".to_owned(),
        code: Some(code.to_owned()),
        position: None,
    }
}

#[tokio::test]
async fn an_answer_is_held_back_when_the_access_is_gone() {
    let scene = Scene::with(ALLOW).await;
    scene.catalog().await.unwrap();
    scene.database.answers.send_replace(false);
    let (client, connection) = (scene.client(), scene.connection.id);
    let call = tokio::spawn(async move { client.catalog(connection).await });
    eventually(|| scene.looked_up() == 2).await;
    scene.set_levels(ASK).await;
    scene.database.answers.send_replace(true);
    let refused = soon(call).await.unwrap();
    assert!(matches!(refused, Err(BrokerError::NeedsApproval)));
}

#[tokio::test]
async fn looking_around_counts_as_running() {
    let scene = Scene::with(ALLOW).await;
    scene.catalog().await.unwrap();
    scene.database.answers.send_replace(false);
    let calls: Vec<_> = (0..4)
        .map(|_| {
            let (client, connection) = (scene.client(), scene.connection.id);
            tokio::spawn(async move { client.catalog(connection).await })
        })
        .collect();
    eventually(|| scene.looked_up() == 5).await;
    let refused = scene.submit("read orders").await;
    assert!(matches!(refused, Err(BrokerError::TooManyRunning)));
    let refused = scene.catalog().await;
    assert!(matches!(refused, Err(BrokerError::TooManyRunning)));
    for call in calls {
        call.abort();
        soon(call).await.unwrap_err();
    }
    scene.database.answers.send_replace(true);
    scene.outcome("read orders").await.done();
}

#[tokio::test]
async fn an_agent_sees_only_its_connections() {
    let scene = Scene::with(ALLOW).await;
    scene.world.save(direct()).await;
    let visible = scene.client().connections().await.unwrap();
    assert_eq!(visible.len(), 1);
    assert_eq!(visible[0].connection.id, scene.connection.id);
    assert_eq!(visible[0].levels, ALLOW);
}

#[tokio::test]
async fn nothing_is_looked_up_when_the_access_goes_while_it_connects() {
    let scene = Scene::with(ALLOW).await;
    scene.database.answers.send_replace(false);
    let (client, connection) = (scene.client(), scene.connection.id);
    let call = tokio::spawn(async move { client.catalog(connection).await });
    eventually(|| scene.database.answers.receiver_count() > 0).await;
    scene.set_levels(ASK).await;
    scene.database.answers.send_replace(true);
    let refused = soon(call).await.unwrap();
    assert!(matches!(refused, Err(BrokerError::NeedsApproval)));
    assert_eq!(scene.looked_up(), 0);
}

#[tokio::test]
async fn being_used_is_not_written_for_every_call() {
    let scene = Scene::with(ALLOW).await;
    scene.outcome("read orders").await.done();
    let mut changes = scene.world.store.changes();
    for _ in 0..3 {
        scene.client().connections().await.unwrap();
    }
    assert!(changes.try_recv().is_err());
}

#[tokio::test]
async fn a_call_over_the_limit_writes_nothing() {
    let scene = Scene::with(ALLOW).await;
    let calls: Vec<_> = (0..4).map(|_| scene.start("read orders\nwait")).collect();
    scene.sees(&["read orders"; 4]).await;
    // Long enough for the next use to be written.
    scene.world.clock.sleep(Duration::from_hours(2));
    let mut changes = scene.world.store.changes();
    for _ in 0..3 {
        let refused = scene.client().connections().await;
        assert!(matches!(refused, Err(BrokerError::TooManyRunning)));
        scene.submit("read orders").await.unwrap_err();
        scene.catalog().await.unwrap_err();
    }
    assert!(changes.try_recv().is_err());
    // It reads nothing either.
    scene.world.execute("alter table agents rename to away");
    let refused = scene.submit("read orders").await;
    assert!(matches!(refused, Err(BrokerError::TooManyRunning)));
    let refused = scene.result(RequestId::generate()).await;
    assert!(matches!(refused, Err(BrokerError::UnknownRequest)));
    scene.world.execute("alter table away rename to agents");
    scene.goes_on();
    for call in calls {
        soon(call).await.unwrap().unwrap().done();
    }
    scene.client().connections().await.unwrap();
    let mut announced = iter::from_fn(|| changes.try_recv().ok());
    assert!(announced.any(|area| matches!(area, Area::AgentUse)));
    assert_eq!(scene.broker.desk.requests.callers(), 0);
}
