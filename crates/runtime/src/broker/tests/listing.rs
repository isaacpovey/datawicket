use std::{iter, time::Duration};

use datawicket_access::Reason;
use datawicket_core::{
    catalog::CatalogObject,
    connection::{Folder, FolderId, RequestId},
    engine::EngineError,
};
use datawicket_store::{Agent, Area, Item, MoveItem};

use super::{
    database::operation,
    scene::{ALLOW, ASK, AgentOutcome, Scene, soon_enough},
};
use crate::{
    broker::{
        AgentFailure, BrokerError, DenyReason, Described, ExpiredSession, ObjectOf,
        VisibleConnection,
    },
    connections::tests::world::{direct, eventually, soon},
};

impl Scene {
    async fn catalog(&self) -> Result<Vec<CatalogObject>, BrokerError> {
        self.client()
            .catalog((self.connection.id, soon_enough()))
            .await
    }

    async fn describe(&self) -> Result<Described, BrokerError> {
        let object = operation("read orders").objects.remove(0);
        let of = ObjectOf {
            connection: self.connection.id,
            object,
        };
        self.client().describe((of, soon_enough())).await
    }

    async fn visible(&self) -> VisibleConnection {
        self.client()
            .connections(soon_enough())
            .await
            .unwrap()
            .remove(0)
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
    let call = tokio::spawn(async move { client.catalog((connection, soon_enough())).await });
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
            tokio::spawn(async move { client.catalog((connection, soon_enough())).await })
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
    let visible = scene.client().connections(soon_enough()).await.unwrap();
    assert_eq!(visible.len(), 1);
    assert_eq!(visible[0].connection.id, scene.connection.id);
    assert_eq!(visible[0].levels, ALLOW);
}

#[tokio::test]
async fn nothing_is_looked_up_when_the_access_goes_while_it_connects() {
    let scene = Scene::with(ALLOW).await;
    scene.database.answers.send_replace(false);
    let (client, connection) = (scene.client(), scene.connection.id);
    let call = tokio::spawn(async move { client.catalog((connection, soon_enough())).await });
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
        scene.client().connections(soon_enough()).await.unwrap();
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
        let refused = scene.client().connections(soon_enough()).await;
        assert!(matches!(refused, Err(BrokerError::TooManyRunning)));
        scene.submit("read orders").await.unwrap_err();
        scene.catalog().await.unwrap_err();
    }
    assert!(changes.try_recv().is_err());
    // It reads nothing either.
    let define_agents_as = |sql: &str| {
        scene.world.execute(&format!(
            "pragma writable_schema = on; update sqlite_schema set sql = {sql} where name = 'agents'"
        ));
    };
    define_agents_as("sql || ' '");
    let refused = scene.submit("read orders").await;
    assert!(matches!(refused, Err(BrokerError::TooManyRunning)));
    let refused = scene.result(RequestId::generate()).await;
    assert!(matches!(refused, Err(BrokerError::UnknownRequest)));
    define_agents_as("rtrim(sql)");
    scene.goes_on();
    for call in calls {
        soon(call).await.unwrap().unwrap().done();
    }
    scene.client().connections(soon_enough()).await.unwrap();
    let mut announced = iter::from_fn(|| changes.try_recv().ok());
    assert!(announced.any(|area| matches!(area, Area::AgentUse)));
    assert_eq!(scene.broker.desk.requests.callers(), 0);
}

#[tokio::test]
async fn a_connection_comes_with_the_folders_it_is_in() {
    let scene = Scene::with(ALLOW).await;
    let saved = scene.world.saved();
    let named = |(name, parent): (&str, Option<FolderId>)| Folder {
        id: FolderId::generate(),
        parent,
        name: name.to_owned(),
        position: 0,
    };
    let outer = named(("Work", None));
    let inner = named(("EU", Some(outer.id)));
    let folder = Some(inner.id);
    saved.create_folder(outer).await.unwrap();
    saved.create_folder(inner).await.unwrap();
    let into_folder = MoveItem {
        item: Item::Connection(scene.connection.id),
        folder,
        position: 0,
    };
    assert!(scene.visible().await.folders.is_empty());
    saved.move_to(into_folder).await.unwrap();
    assert_eq!(scene.visible().await.folders, ["Work", "EU"]);
}

#[tokio::test]
async fn an_expired_aws_session_is_announced_with_its_profile() {
    let scene = Scene::with(ALLOW).await;
    let mut expired = scene.broker.expired_sessions();
    *scene.database.refusal.lock().unwrap() = Some(EngineError::AwsSessionExpired {
        profile: "shop".to_owned(),
    });
    let refused = scene.catalog().await;
    let told = AgentFailure::AwsSessionExpired;
    assert!(matches!(refused, Err(BrokerError::Failed(why)) if why == told));
    let announced = ExpiredSession {
        profile: "shop".to_owned(),
        agent: scene.agent.identity.clone(),
        name: "Claude Code".to_owned(),
    };
    assert_eq!(expired.try_recv().unwrap(), announced);

    // Not again and again, but once more when the person did not see it.
    scene.catalog().await.unwrap_err();
    assert!(expired.try_recv().is_err());
    scene.world.clock.sleep(Duration::from_mins(10));
    let outcome = scene.outcome("read orders").await;
    let AgentOutcome::Failed { error, .. } = outcome else {
        panic!("{outcome:?}")
    };
    assert_eq!(error, told);
    assert_eq!(expired.try_recv().unwrap(), announced);
}

#[tokio::test]
async fn shutting_down_ends_every_look_and_refuses_new_ones() {
    let scene = Scene::with(ALLOW).await;
    scene.catalog().await.unwrap();
    scene.database.answers.send_replace(false);
    let (client, connection) = (scene.client(), scene.connection.id);
    let call = tokio::spawn(async move { client.catalog((connection, soon_enough())).await });
    eventually(|| scene.looked_up() == 2).await;

    soon(scene.broker.shut_down()).await;

    // Nobody waits any more for what was under way.
    assert_eq!(scene.database.answers.receiver_count(), 0);
    let refusals = [
        soon(call).await.unwrap().err(),
        scene.catalog().await.err(),
        scene.describe().await.err(),
        scene.client().connections(soon_enough()).await.err(),
        scene.result(RequestId::generate()).await.err(),
    ];
    for refused in refusals {
        assert!(matches!(refused, Some(BrokerError::Ending)), "{refused:?}");
    }
    assert_eq!(scene.looked_up(), 2);
}
