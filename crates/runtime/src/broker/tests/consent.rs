use std::{collections::BTreeSet, path::PathBuf, pin::pin, slice, sync::Arc, time::Duration};

use datawicket_core::{
    agent::{AgentIdentity, Caller, ScriptIdentity},
    connection::{Connection, Environment},
    operation::Risk,
};
use datawicket_store::{Agent, Checked, NewGrant, StoreError};
use futures_util::FutureExt;
use time::OffsetDateTime;
use tokio_util::task::AbortOnDropHandle;

use super::scene::{ALLOW, Scene, unverified, verified};
use crate::{
    broker::{
        AgentAccess, AgentClient, Appears, BrokerError, ConsentAnswer, ConsentVerdict, DecideError,
        DenyReason, Outcome, PendingConsent,
    },
    connections::tests::world::soon,
};

async fn stranger() -> Scene {
    let mut scene = Scene::with(ALLOW).await;
    scene.agent.identity = unverified(7);
    scene
}

impl Scene {
    async fn sheet(&self) -> Arc<PendingConsent> {
        let mut consent = self.broker.consent();
        let shown = soon(consent.wait_for(Option::is_some)).await.unwrap();
        Arc::clone(shown.as_ref().unwrap())
    }

    async fn answer(
        &self,
        (sheet, verdict): (&PendingConsent, ConsentVerdict),
    ) -> Result<(), DecideError> {
        let consent = sheet.id;
        let answer = ConsentAnswer { consent, verdict };
        self.broker.decide_consent(answer).await
    }

    async fn known(&self) -> Vec<Agent> {
        let agents = self.agents().load_agents().await.unwrap();
        let trusted = agents.into_iter().map(|agent| match agent {
            Checked::Trusted(agent) => agent,
            Checked::Tampered(_) => panic!("tampered"),
        });
        trusted.collect()
    }
}

fn connect(connections: &[Connection]) -> ConsentVerdict {
    let connections = connections.to_vec();
    ConsentVerdict::Connect { connections }
}

#[tokio::test]
async fn an_unknown_agent_waits_for_the_person() {
    let scene = stranger().await;
    let call = scene.start("read orders");
    let sheet = scene.sheet().await;
    assert_eq!(sheet.caller, super::scene::caller(&unverified(7)));
    assert!(scene.database.connected_to.lock().unwrap().is_empty());
    let verdict = connect(slice::from_ref(&scene.connection));
    scene.answer((&sheet, verdict.clone())).await.unwrap();
    soon(call).await.unwrap().unwrap().done();
    let again = scene.answer((&sheet, verdict)).await;
    assert!(matches!(again, Err(DecideError::NotWaiting)));
    // Never again.
    scene.outcome("read orders").await.done();
    let known = scene.known().await;
    assert_eq!(known.len(), 2);
    let let_in = known.iter().find(|it| it.identity == sheet.caller.identity);
    assert_eq!(let_in.unwrap().signer, sheet.caller.signer);
}

#[tokio::test]
async fn a_sheet_is_answered_once() {
    let scene = stranger().await;
    let call = scene.start("read orders");
    let sheet = scene.sheet().await;
    let (one, other) = tokio::join!(
        scene.answer((&sheet, connect(slice::from_ref(&scene.connection)))),
        scene.answer((&sheet, ConsentVerdict::Block)),
    );
    one.unwrap();
    assert!(matches!(other, Err(DecideError::NotWaiting)));
    soon(call).await.unwrap().unwrap().done();
}

#[tokio::test(start_paused = true)]
async fn an_answer_given_while_the_agents_are_read_counts() {
    let scene = stranger().await;
    let first = scene.start("read orders");
    let sheet = scene.sheet().await;
    let (broker, connection) = (scene.broker.clone(), scene.connection.clone());
    let answer = ConsentAnswer {
        consent: sheet.id,
        verdict: connect(&[connection]),
    };
    scene.settles().await;
    scene.at_next_look(move || async move { broker.decide_consent(answer).await.unwrap() });
    // Reads the agents, and only then sees that the sheet is closed.
    scene.outcome("read carts").await.done();
    soon(first).await.unwrap().unwrap().done();
}

#[tokio::test]
async fn an_agent_sees_only_what_was_ticked() {
    let scene = stranger().await;
    let call = scene.start("read orders");
    let sheet = scene.sheet().await;
    scene.answer((&sheet, connect(&[]))).await.unwrap();
    let outcome = soon(call).await.unwrap().unwrap();
    assert!(matches!(outcome, Outcome::Denied { .. }));
    assert!(scene.database.connected_to.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_blocked_agent_is_not_asked_about_again() {
    let scene = stranger().await;
    let call = scene.start("read orders");
    let sheet = scene.sheet().await;
    scene.answer((&sheet, ConsentVerdict::Block)).await.unwrap();
    let refused = soon(call).await.unwrap();
    assert!(matches!(refused, Err(BrokerError::Blocked)));
    let refused = scene.submit("read orders").await;
    assert!(matches!(refused, Err(BrokerError::Blocked)));
    assert!(scene.broker.consent().borrow().is_none());
}

#[tokio::test(start_paused = true)]
async fn one_sheet_at_a_time_for_ten_minutes() {
    let mut scene = stranger().await;
    let started = scene.world.elapsed();
    let waited = scene.submit("read orders").await;
    assert!(matches!(waited, Err(BrokerError::AwaitingConsent)));
    assert_eq!(scene.world.elapsed() - started, Duration::from_secs(50));
    let sheet = scene.sheet().await;

    // The same agent does not start another.
    let again = scene.submit("read orders").await;
    assert!(matches!(again, Err(BrokerError::AwaitingConsent)));
    assert_eq!(scene.sheet().await, sheet);

    scene.agent.identity = verified("com.example.other");
    let other = scene.submit("read orders").await;
    assert!(matches!(other, Err(BrokerError::AnotherAgentIsAsking)));

    tokio::time::sleep(Duration::from_mins(10)).await;
    assert!(scene.broker.consent().borrow().is_none());
    let late = scene
        .answer((&sheet, connect(slice::from_ref(&scene.connection))))
        .await;
    assert!(matches!(late, Err(DecideError::NotWaiting)));
    assert_eq!(scene.known().await.len(), 1);
}

#[tokio::test(start_paused = true)]
async fn a_late_answer_does_not_count_before_the_sheet_is_gone() {
    let scene = stranger().await;
    let call = scene.start("read orders");
    let sheet = scene.sheet().await;
    // Tokio's clock stands still while the Mac sleeps.
    scene.world.clock.sleep(Duration::from_mins(10));
    let late = scene
        .answer((&sheet, connect(slice::from_ref(&scene.connection))))
        .await;
    assert!(matches!(late, Err(DecideError::NotWaiting)));
    call.abort();
}

#[tokio::test(start_paused = true)]
async fn a_lapsed_agent_is_asked_about_and_keeps_its_id() {
    let scene = Scene::with(ALLOW).await;
    let day = Duration::from_hours(24);
    scene.world.clock.sleep(89 * day);
    scene.outcome("read orders").await.done();
    // Counted from the last time it was used.
    scene.world.clock.sleep(89 * day);
    scene.outcome("read orders").await.done();
    scene.world.clock.sleep(90 * day);
    let call = scene.start("read orders");
    let sheet = scene.sheet().await;
    let verdict = connect(slice::from_ref(&scene.connection));
    scene.answer((&sheet, verdict)).await.unwrap();
    call.await.unwrap().unwrap().done();
    let [agent] = &scene.known().await[..] else {
        panic!("not one agent")
    };
    assert_eq!(agent.id, scene.agent.id);
    assert_eq!(agent.connections, BTreeSet::from([scene.connection.id]));
}

#[tokio::test]
async fn a_result_is_never_a_reason_to_ask() {
    let scene = stranger().await;
    let id = datawicket_core::connection::RequestId::generate();
    let refused = scene.result(id).await;
    assert!(matches!(refused, Err(BrokerError::UnknownRequest)));
    assert!(scene.broker.consent().borrow().is_none());
}

#[tokio::test]
async fn an_agent_changed_outside_the_app_is_unknown() {
    let scene = Scene::with(ALLOW).await;
    scene.world.execute("update agents set seal = x'00'");
    let call = scene.start("read orders");
    scene.sheet().await;
    assert!(scene.database.runs().is_empty());
    call.abort();
}

#[tokio::test]
async fn an_agent_removed_meanwhile_gets_no_answer() {
    let scene = Scene::with(ALLOW).await;
    let call = scene.start("read orders\nwait");
    scene.sees(&["read orders"]).await;
    scene.agents().delete(scene.agent.id).await.unwrap();
    let outcome = soon(call).await.unwrap().unwrap();
    assert!(matches!(
        outcome,
        Outcome::Denied {
            reason: DenyReason::AgentRemoved,
            ..
        }
    ));
}

#[tokio::test]
async fn pausing_closes_the_sheet() {
    let scene = stranger().await;
    let call = scene.start("read orders");
    let sheet = scene.sheet().await;
    let paused = scene.broker.set_agent_access(AgentAccess::Paused);
    paused.await.unwrap();
    assert!(scene.broker.consent().borrow().is_none());
    let refused = soon(call).await.unwrap();
    assert!(matches!(refused, Err(BrokerError::Paused)));
    let late = scene.answer((&sheet, connect(&[]))).await;
    assert!(matches!(late, Err(DecideError::NotWaiting)));
}

#[tokio::test]
async fn a_pause_that_cannot_be_saved_still_ends_what_was_open() {
    let scene = stranger().await;
    let call = scene.start("read orders");
    scene.sheet().await;
    let grant = NewGrant {
        agent: scene.agent.id,
        connection: scene.connection.clone(),
        up_to: Risk::Change,
        until: OffsetDateTime::UNIX_EPOCH,
    };
    let agents = scene.agents();
    agents.save_temporary_grant(grant).await.unwrap();
    scene.world.refuse_changes_to("settings");
    let paused = scene.broker.set_agent_access(AgentAccess::Paused).await;
    assert!(matches!(paused, Err(StoreError::Database(_))), "{paused:?}");
    assert!(scene.broker.consent().borrow().is_none());
    assert_eq!(agents.load_temporary_grants().await.unwrap(), []);
    soon(call).await.unwrap().unwrap_err();
}

#[tokio::test]
async fn an_answer_that_cannot_be_saved_is_told() {
    let scene = stranger().await;
    let call = scene.start("read orders");
    let sheet = scene.sheet().await;
    scene
        .world
        .execute("alter table agents rename to kept; create view agents as select * from kept");
    let answered = scene.answer((&sheet, connect(&[]))).await;
    assert!(matches!(answered, Err(DecideError::Store(_))));
    let refused = soon(call).await.unwrap();
    assert!(matches!(refused, Err(BrokerError::ConsentNotSaved)));
}

#[tokio::test(start_paused = true)]
async fn a_program_that_was_refused_or_ignored_rests() {
    for verdict in [Some(ConsentVerdict::Block), None] {
        let mut scene = stranger().await;
        let call = scene.start("read orders");
        let sheet = scene.sheet().await;
        match verdict {
            Some(verdict) => scene.answer((&sheet, verdict)).await.unwrap(),
            None => {
                let mut consent = scene.broker.consent();
                consent.wait_for(Option::is_none).await.unwrap();
            }
        }
        call.await.unwrap().unwrap_err();

        // It changes one byte of itself.
        scene.agent.identity = unverified(8);
        let refused = scene.submit("read orders").await;
        assert!(matches!(refused, Err(BrokerError::AskedRecently)));
        assert!(scene.broker.consent().borrow().is_none());

        let mut elsewhere = super::scene::caller(&unverified(9));
        elsewhere.path = "/Applications/Codex".into();
        let client = scene.broker.client(elsewhere);
        let asked = client.submit(scene.request("read orders")).await;
        assert!(matches!(asked, Err(BrokerError::AwaitingConsent)));
        let sheet = scene.sheet().await;
        scene.answer((&sheet, connect(&[]))).await.unwrap();

        tokio::time::sleep(Duration::from_mins(10)).await;
        let asked = scene.submit("read orders").await;
        assert!(matches!(asked, Err(BrokerError::AwaitingConsent)));
    }
}

#[tokio::test(start_paused = true)]
async fn a_script_rests_apart_from_others_of_its_interpreter() {
    let mut scene = stranger().await;
    scene.submit("read orders").await.unwrap_err();
    tokio::time::sleep(Duration::from_mins(10)).await;
    let AgentIdentity::Unverified {
        path, code_hash, ..
    } = unverified(7)
    else {
        panic!("verified")
    };
    scene.agent.identity = AgentIdentity::Unverified {
        path,
        code_hash,
        script: Some(ScriptIdentity {
            path: "/usr/local/lib/other.js".into(),
            sha256: [7; 32],
        }),
    };
    let asked = scene.submit("read orders").await;
    assert!(matches!(asked, Err(BrokerError::AwaitingConsent)));
}

#[tokio::test(start_paused = true)]
async fn a_pause_during_the_look_at_the_agents_counts() {
    let scene = stranger().await;
    let broker = scene.broker.clone();
    scene.settles().await;
    // After it was read that agents may connect, and before a sheet is opened.
    scene.at_next_look(move || async move {
        let paused = broker.set_agent_access(AgentAccess::Paused);
        paused.await.unwrap();
    });
    let refused = scene.submit("read orders").await;
    assert!(matches!(refused, Err(BrokerError::Paused)));
}

/// Another file of the same program for each number.
fn program((name, file): (&str, u8)) -> Caller {
    let path = PathBuf::from("/Applications").join(name);
    Caller {
        path: path.clone(),
        ..super::scene::caller(&AgentIdentity::Unverified {
            path,
            code_hash: vec![file],
            script: None,
        })
    }
}

impl Scene {
    /// Stays connected until the test drops the client. Asks and gives up on the answer.
    async fn asks(&self, who: (&str, u8)) -> (AgentClient, Option<BrokerError>) {
        let client = self.broker.client(program(who));
        let refused = client.submit(self.request("read orders")).await.err();
        (client, refused)
    }

    async fn no_sheet(&self) {
        let mut consent = self.broker.consent();
        drop(soon(consent.wait_for(Option::is_none)).await.unwrap());
    }
}

fn has_to_wait(refused: Option<&BrokerError>) -> bool {
    matches!(refused, Some(BrokerError::AnotherAgentIsAsking))
}

fn is_asked_about(refused: Option<&BrokerError>) -> bool {
    matches!(refused, Some(BrokerError::AwaitingConsent))
}

#[tokio::test(start_paused = true)]
async fn a_sheet_that_nobody_waits_for_goes_to_whoever_was_turned_away_first() {
    let scene = stranger().await;
    let (first, refused) = scene.asks(("Copies", 1)).await;
    assert!(is_asked_about(refused.as_ref()));
    // It is still connected, although no call waits any more.
    let sheet = scene.sheet().await;
    let (_second, refused) = scene.asks(("Codex", 1)).await;
    assert!(has_to_wait(refused.as_ref()));
    let (_copy, refused) = scene.asks(("Copied", 1)).await;
    assert!(has_to_wait(refused.as_ref()));
    assert_eq!(scene.sheet().await, sheet);

    drop(first);
    scene.no_sheet().await;
    for other in ["Copied", "Copies"] {
        let (_client, refused) = scene.asks((other, 2)).await;
        assert!(has_to_wait(refused.as_ref()), "{other}");
    }
    let (second, refused) = scene.asks(("Codex", 1)).await;
    assert!(is_asked_about(refused.as_ref()));

    drop(second);
    scene.no_sheet().await;
    let (third, refused) = scene.asks(("Copied", 1)).await;
    assert!(is_asked_about(refused.as_ref()));

    // The next one does not ask again, which holds up the others for a minute only.
    drop(third);
    scene.no_sheet().await;
    let (_client, refused) = scene.asks(("Cursor", 1)).await;
    assert!(has_to_wait(refused.as_ref()));
    tokio::time::sleep(Duration::from_mins(1)).await;
    let (_client, refused) = scene.asks(("Cursor", 1)).await;
    assert!(is_asked_about(refused.as_ref()));
}

#[tokio::test(start_paused = true)]
async fn no_sheet_is_held_for_a_program_that_was_refused() {
    let scene = stranger().await;
    let (_first, _) = scene.asks(("Copies", 1)).await;
    let (_other_file, refused) = scene.asks(("Copies", 2)).await;
    assert!(has_to_wait(refused.as_ref()));
    let sheet = scene.sheet().await;
    scene.answer((&sheet, ConsentVerdict::Block)).await.unwrap();
    let (_second, refused) = scene.asks(("Codex", 1)).await;
    assert!(is_asked_about(refused.as_ref()));
}

impl Scene {
    fn in_production(&self) -> Connection {
        Connection {
            environment: Environment::Production,
            ..self.connection.clone()
        }
    }

    /// Asks, and leaves while its sheet is open.
    async fn asks_and_leaves(&self, who: (&str, u8)) {
        let client = self.broker.client(program(who));
        let request = self.request("read orders");
        let call = tokio::spawn(async move { client.submit(request).await });
        self.sheet().await;
        call.abort();
        self.no_sheet().await;
    }
}

fn has_changed(answered: &Result<(), DecideError>) -> bool {
    matches!(answered, Err(DecideError::Store(error)) if matches!(**error, StoreError::ChangedMeanwhile))
}

impl Scene {
    /// The sheet of a copy that asks now, and its call.
    async fn asks_now(&self, copy: &str) -> (Arc<PendingConsent>, AbortOnDropHandle<()>) {
        let client = self.broker.client(program((copy, 1)));
        let request = self.request("read orders");
        let call = async move { drop(client.submit(request).await) };
        let call = AbortOnDropHandle::new(tokio::spawn(call));
        (self.sheet().await, call)
    }

    /// Asks and leaves.
    async fn floods(&self, copy: &str) -> Appears {
        let (sheet, call) = self.asks_now(copy).await;
        drop(call);
        self.no_sheet().await;
        sheet.appears
    }
}

#[tokio::test(start_paused = true)]
async fn after_three_without_an_answer_no_sheet_opens_by_itself() {
    let scene = stranger().await;
    for copy in ["one", "two"] {
        assert_eq!(scene.floods(copy).await, Appears::ByItself);
    }
    let (sheet, call) = scene.asks_now("three").await;
    assert_eq!(sheet.appears, Appears::ByItself);
    scene.broker.put_aside(sheet.id);
    drop(call);
    scene.no_sheet().await;
    assert_eq!(scene.floods("four").await, Appears::WhenOpened);
    tokio::time::sleep(Duration::from_mins(10)).await;
    assert_eq!(scene.floods("five").await, Appears::ByItself);
}

#[tokio::test(start_paused = true)]
async fn one_that_was_put_aside_and_left_counts_once() {
    let scene = stranger().await;
    for copy in ["one", "two"] {
        let (sheet, call) = scene.asks_now(copy).await;
        scene.broker.put_aside(sheet.id);
        drop(call);
        scene.no_sheet().await;
    }
    assert_eq!(scene.floods("three").await, Appears::ByItself);
}

#[tokio::test(start_paused = true)]
async fn sheets_open_by_themselves_again_after_an_answer() {
    for verdict in [connect(&[]), ConsentVerdict::Block] {
        let scene = stranger().await;
        for copy in ["one", "two", "three"] {
            scene.floods(copy).await;
        }
        let (sheet, call) = scene.asks_now("four").await;
        assert_eq!(sheet.appears, Appears::WhenOpened);
        scene.answer((&sheet, verdict)).await.unwrap();
        drop(call);
        assert_eq!(scene.floods("five").await, Appears::ByItself);
    }
}

#[tokio::test]
async fn an_answer_is_for_what_was_shown() {
    let scene = stranger().await;
    let call = scene.start("read orders");
    let sheet = scene.sheet().await;
    let now = scene.in_production();
    scene.world.saved().update(now.clone()).await.unwrap();
    let shown = connect(slice::from_ref(&scene.connection));
    assert!(has_changed(&scene.answer((&sheet, shown)).await));
    assert_eq!(scene.known().await.len(), 1);

    assert_eq!(scene.sheet().await, sheet);
    scene.answer((&sheet, connect(&[now]))).await.unwrap();
    soon(call).await.unwrap().unwrap().done();
}

#[tokio::test]
async fn a_program_that_left_during_an_answer_that_does_not_count_is_gone() {
    let scene = stranger().await;
    let call = scene.start("read orders");
    let sheet = scene.sheet().await;
    let now = scene.in_production();
    scene.world.saved().update(now).await.unwrap();
    // Nothing can be saved until this is closed.
    let file = rusqlite::Connection::open(&scene.world.path).unwrap();
    file.execute_batch("begin immediate").unwrap();
    let shown = connect(slice::from_ref(&scene.connection));
    let mut answer = pin!(scene.answer((&sheet, shown)));
    // The sheet is taken from here on.
    assert!(answer.as_mut().now_or_never().is_none());
    call.abort();
    scene.disconnect_everyone();
    scene.settles().await;
    drop(file);
    assert!(has_changed(&soon(answer).await));
    scene.no_sheet().await;
}

#[tokio::test(start_paused = true)]
async fn not_now_lets_a_program_rest_whatever_its_connection_does() {
    let mut scene = stranger().await;
    let call = scene.start("read orders");
    let sheet = scene.sheet().await;
    scene.broker.put_aside(sheet.id);
    // It can still be answered for as long as somebody waits.
    assert_eq!(scene.sheet().await, sheet);
    call.abort();
    scene.disconnect_everyone();
    scene.no_sheet().await;
    for file in [7, 8] {
        scene.agent.identity = unverified(file);
        let refused = scene.submit("read orders").await;
        assert!(matches!(refused, Err(BrokerError::AskedRecently)));
    }
    tokio::time::sleep(Duration::from_mins(10)).await;
    let asked = scene.submit("read orders").await;
    assert!(is_asked_about(asked.err().as_ref()));
}

#[tokio::test(start_paused = true)]
async fn letting_a_program_in_ends_its_rest() {
    let mut scene = stranger().await;
    let call = scene.start("read orders");
    let sheet = scene.sheet().await;
    scene.broker.put_aside(sheet.id);
    scene.answer((&sheet, connect(&[]))).await.unwrap();
    call.await.unwrap().unwrap();
    scene.agent.identity = unverified(8);
    let asked = scene.submit("read orders").await;
    assert!(is_asked_about(asked.err().as_ref()));
}

#[tokio::test(start_paused = true)]
async fn a_program_that_keeps_leaving_rests() {
    let scene = stranger().await;
    scene.asks_and_leaves(("Copies", 1)).await;
    tokio::time::sleep(Duration::from_secs(61)).await;
    scene.asks_and_leaves(("Copies", 1)).await;
    tokio::time::sleep(Duration::from_secs(59)).await;
    scene.asks_and_leaves(("Copies", 2)).await;
    let (_client, refused) = scene.asks(("Copies", 1)).await;
    assert!(matches!(refused, Some(BrokerError::AskedRecently)));
    let (_client, refused) = scene.asks(("Codex", 1)).await;
    assert!(is_asked_about(refused.as_ref()));
}
