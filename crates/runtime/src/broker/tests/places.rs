//! An approval holds for the connection as the person saw it.

use datawicket_core::connection::{Connection, Environment, FolderId, HostPort};
use datawicket_store::{Item, MoveItem};

use super::scene::{ALLOW, ASK, AgentOutcome, Scene};
use crate::{
    broker::{AgentFailure, Outcome, Verdict},
    connections::{
        Owner, SessionKey,
        tests::world::{eventually, soon},
    },
};

fn elsewhere(connection: &Connection) -> Vec<Connection> {
    let mut hosts = connection.clone();
    hosts.target.hosts = vec![HostPort {
        host: "db.activity.example".to_owned(),
        port: 5432,
    }];
    let mut database = connection.clone();
    database.target.database = Some("activity".to_owned());
    let name = "activity".to_owned();
    let renamed = Connection {
        name,
        ..connection.clone()
    };
    let environment = Environment::Production;
    let production = Connection {
        environment,
        ..connection.clone()
    };
    vec![hosts, database, renamed, production]
}

fn is_changed(outcome: &AgentOutcome) -> bool {
    matches!(
        outcome,
        Outcome::Failed {
            error: AgentFailure::ConnectionChanged,
            ..
        }
    )
}

#[tokio::test]
async fn changing_the_connection_withdraws_the_question() {
    let places = elsewhere(&Scene::new().await.connection);
    for change in 0..places.len() {
        let scene = Scene::with(ASK).await;
        let call = scene.start("change orders");
        let question = scene.question().await;
        let changed = elsewhere(&scene.connection).remove(change);
        scene.world.saved().update(changed).await.unwrap();
        // Either may be first.
        scene.decide((&question, Verdict::RunOnce)).await.ok();
        assert!(is_changed(&soon(call).await.unwrap().unwrap()));
        assert!(scene.database.runs().is_empty());
        assert!(scene.broker.approvals().borrow().is_empty());
    }
}

#[tokio::test(start_paused = true)]
async fn an_approval_does_not_follow_the_connection() {
    let scene = Scene::with(ASK).await;
    let call = scene.start("change orders");
    let question = scene.question().await;
    let changed = elsewhere(&scene.connection).remove(0);
    let saved = scene.world.saved();
    scene.settles().await;
    // After the approval was found to be in time.
    scene.at_next_look(move || async move { saved.update(changed).await.unwrap() });
    let decided = scene.decide((&question, Verdict::RunOnce)).await;
    decided.unwrap();
    assert!(is_changed(&soon(call).await.unwrap().unwrap()));
    assert!(scene.database.runs().is_empty());
    let connected_to = scene.database.connected_to.lock().unwrap();
    assert_eq!(connected_to.len(), 1);
}

#[tokio::test]
async fn deleting_the_connection_ends_the_request() {
    for approve in [Verdict::RunOnce, Verdict::Reject { note: None }] {
        let scene = Scene::with(ASK).await;
        let call = scene.start("change orders");
        let question = scene.question().await;
        scene
            .world
            .saved()
            .delete(scene.connection.id)
            .await
            .unwrap();
        let outcome = soon(call).await.unwrap().unwrap();
        // Which of the two is seen first is a matter of luck.
        assert!(matches!(
            outcome,
            Outcome::Denied { .. } | Outcome::Failed { .. }
        ));
        scene.decide((&question, approve)).await.unwrap_err();
        assert!(scene.database.runs().is_empty());
    }
}

#[tokio::test]
async fn a_connection_that_changes_while_it_opens_is_not_used() {
    let places = elsewhere(&Scene::new().await.connection);
    for change in 0..places.len() {
        let scene = Scene::with(ALLOW).await;
        scene.database.answers.send_replace(false);
        let call = scene.start("change orders");
        eventually(|| scene.database.answers.receiver_count() > 0).await;
        let changed = elsewhere(&scene.connection).remove(change);
        scene.world.saved().update(changed).await.unwrap();
        scene.database.answers.send_replace(true);
        let outcome = soon(call).await.unwrap().unwrap();
        assert!(is_changed(&outcome));
        assert!(scene.database.runs().is_empty());
    }
}

#[tokio::test]
async fn a_connection_that_changes_while_an_approved_run_opens_it_is_not_used() {
    let places = elsewhere(&Scene::new().await.connection);
    for change in 0..places.len() {
        let scene = Scene::with(ASK).await;
        let call = scene.start("change orders");
        let question = scene.question().await;
        scene.world.connections.close(SessionKey {
            connection: scene.connection.id,
            owner: Owner::Agent(scene.agent.id),
        });
        scene.database.answers.send_replace(false);
        let approve = Verdict::RunOnce;
        scene.decide((&question, approve)).await.unwrap();
        eventually(|| scene.database.answers.receiver_count() > 0).await;
        let changed = elsewhere(&scene.connection).remove(change);
        scene.world.saved().update(changed).await.unwrap();
        scene.database.answers.send_replace(true);
        let outcome = soon(call).await.unwrap().unwrap();
        assert!(matches!(outcome, Outcome::Failed { .. }));
        assert!(scene.database.runs().is_empty());
    }
}

#[tokio::test]
async fn moving_the_connection_in_the_sidebar_changes_nothing() {
    let scene = Scene::with(ASK).await;
    let call = scene.start("change orders");
    let question = scene.question().await;
    let saved = scene.world.saved();
    let folder = datawicket_core::connection::Folder {
        id: FolderId::generate(),
        parent: None,
        name: "shop".to_owned(),
        position: 0,
    };
    let id = folder.id;
    saved.create_folder(folder).await.unwrap();
    saved
        .move_to(MoveItem {
            item: Item::Connection(scene.connection.id),
            folder: Some(id),
            position: 0,
        })
        .await
        .unwrap();
    scene.decide((&question, Verdict::RunOnce)).await.unwrap();
    soon(call).await.unwrap().unwrap().done();
}

#[tokio::test]
async fn a_run_stops_when_its_connection_is_changed() {
    let places = elsewhere(&Scene::new().await.connection);
    for change in 0..places.len() {
        let scene = Scene::with(ALLOW).await;
        let call = scene.start("change orders\nwait\nchange carts");
        scene.sees(&["change orders"]).await;
        let changed = elsewhere(&scene.connection).remove(change);
        scene.world.saved().update(changed).await.unwrap();
        let outcome = soon(call).await.unwrap().unwrap();
        // Another server or database also closes the session, which may be noticed first.
        assert!(is_changed(&outcome) || change < 2);
        assert!(matches!(outcome, Outcome::Failed { changes, .. } if changes.listed.len() == 1));
        assert_eq!(scene.database.sent(), ["change orders"]);
    }
}

#[tokio::test(start_paused = true)]
async fn a_connection_that_changes_during_the_check_counts() {
    let scene = Scene::with(ALLOW).await;
    let call = scene.start("read orders\nwait\nread carts");
    scene.sees(&["read orders"]).await;
    let renamed = elsewhere(&scene.connection).remove(2);
    let saved = scene.world.saved();
    scene.settles().await;
    // Between reading the connection and letting the operation through.
    scene.at_next_look(move || async move { saved.update(renamed).await.unwrap() });
    scene.goes_on();
    assert!(is_changed(&soon(call).await.unwrap().unwrap()));
    assert_eq!(scene.database.sent(), ["read orders"]);
}

#[tokio::test(start_paused = true)]
async fn an_hour_is_not_given_on_another_connection() {
    let scene = Scene::with(ASK).await;
    let call = scene.start("change orders");
    let question = scene.question().await;
    let renamed = elsewhere(&scene.connection).remove(2);
    let saved = scene.world.saved();
    scene.settles().await;
    // After the answer was found to be in time.
    scene.at_next_look(move || async move { saved.update(renamed).await.unwrap() });
    let hour = Verdict::AllowChangesForAnHour;
    scene.decide((&question, hour)).await.unwrap();
    assert!(is_changed(&soon(call).await.unwrap().unwrap()));
    let grants = scene.agents().load_temporary_grants().await.unwrap();
    assert!(grants.is_empty());
}

#[tokio::test]
async fn a_question_about_another_connection_is_withdrawn() {
    let scene = Scene::with(ASK).await;
    let call = scene.start("change orders");
    scene.question().await;
    let renamed = elsewhere(&scene.connection).remove(2);
    scene.world.saved().update(renamed).await.unwrap();
    assert!(is_changed(&soon(call).await.unwrap().unwrap()));
    assert!(scene.broker.approvals().borrow().is_empty());
}

#[tokio::test]
async fn a_connection_changed_outside_the_app_ends_the_run() {
    let scene = Scene::with(ALLOW).await;
    let call = scene.start("read orders\nwait\nread carts");
    scene.sees(&["read orders"]).await;
    scene.world.execute("update connections set seal = x'00'");
    scene.goes_on();
    assert!(is_changed(&soon(call).await.unwrap().unwrap()));
    assert_eq!(scene.database.sent(), ["read orders"]);
}

#[tokio::test]
async fn editing_a_paired_reader_withdraws_the_question() {
    let scene = Scene::with(ASK).await;
    let reader = scene.pair_reader().await;
    let saved = scene.world.saved();
    let mut agent = scene.agent.clone();
    agent.connections.insert(reader.id);
    scene.save_agent(&agent).await;

    let call = scene.start("read orders");
    let question = scene.question().await;
    saved.update(elsewhere(&reader).remove(0)).await.unwrap();
    scene.decide((&question, Verdict::RunOnce)).await.ok();
    assert!(is_changed(&soon(call).await.unwrap().unwrap()));
    assert!(scene.database.runs().is_empty());
}
