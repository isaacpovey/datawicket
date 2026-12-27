use std::{collections::BTreeSet, sync::Arc, time::Duration};

use datawicket_access::{Access, Reason};
use datawicket_core::{
    catalog::{ObjectKind, ObjectRef},
    connection::{AgentId, ConnectionId},
    engine::RunSummary,
    operation::Risk,
    value::Value,
};
use datawicket_store::{Agent, Area};
use time::{Duration as TimeSpan, OffsetDateTime};
use tokio::sync::broadcast;

use super::{
    database::operation,
    scene::{ALLOW, Scene, unverified, verified},
};
use crate::broker::{
    ChangeEnding, Changes, DenyReason, NamedValue, Outcome, WhyAsked,
    covers::{Admission, Covers, highest_risk},
    journal::{Closed, Halt, Journal},
    result::Collector,
    size::value_size,
    standing::{Judgement, find_agent, has_changed},
};

const NOW: OffsetDateTime = OffsetDateTime::UNIX_EPOCH;

#[test]
fn a_run_is_held_to_what_covers_it() {
    let allow = Judgement::Allow;
    let reason = Reason::ConnectionLevel(Risk::Change);
    let ask = Judgement::Ask(reason);
    let deny = Judgement::Deny(DenyReason::Rule(reason));
    let asked = Admission::Ask(WhyAsked::Rule(reason));
    let more = Admission::Ask(WhyAsked::MoreThanItSeemed);
    let denied = Admission::Deny(DenyReason::Rule(reason));
    let rules = |expected| Covers::Rules { expected };
    let approval = |up_to| Covers::Approval { up_to };
    for (covers, judgement, risk, expected) in [
        (rules(Risk::Read), allow, Risk::Read, Admission::Admit),
        (rules(Risk::Read), allow, Risk::Change, more),
        (rules(Risk::Change), allow, Risk::Change, Admission::Admit),
        (rules(Risk::Change), allow, Risk::High, Admission::Admit),
        (rules(Risk::Change), ask, Risk::High, asked),
        (rules(Risk::High), deny, Risk::Read, denied),
        (approval(Risk::Read), ask, Risk::Read, Admission::Admit),
        (approval(Risk::Read), ask, Risk::Change, more),
        (approval(Risk::Read), allow, Risk::Change, more),
        (approval(Risk::Change), ask, Risk::Read, Admission::Admit),
        (
            approval(Risk::Change),
            allow,
            Risk::Change,
            Admission::Admit,
        ),
        (approval(Risk::Change), ask, Risk::High, more),
        (approval(Risk::High), ask, Risk::High, Admission::Admit),
        (approval(Risk::High), deny, Risk::High, denied),
        (approval(Risk::High), deny, Risk::Read, denied),
    ] {
        assert_eq!(
            covers.admission((judgement, risk)),
            expected,
            "{covers:?} {risk:?}"
        );
    }
}

#[test]
fn only_a_run_that_may_change_data_is_not_read_only() {
    for (source, expected) in [("read a", true), ("change a", false), ("high a", false)] {
        let known = [operation("read b"), operation(source)];
        let risk = highest_risk(&known);
        assert_eq!(Covers::Rules { expected: risk }.is_read_only(), expected);
        assert_eq!(Covers::Approval { up_to: risk }.is_read_only(), expected);
    }
    assert_eq!(highest_risk(&[]), Risk::Read);
}

fn journal(expected: Risk) -> Journal {
    Journal::new(Covers::Rules { expected })
}

#[test]
fn a_change_may_have_run_until_the_engine_says_it_is_done() {
    let mut journal = journal(Risk::Change);
    let sources = ["change a", "read b", "change c", "change d"].map(operation);
    for (index, operation) in sources.iter().enumerate() {
        journal.admit(operation);
        if index < 3 {
            journal.started((index, operation));
        }
    }
    journal.done((1, Some(9)));
    journal.done((2, Some(3)));
    let Closed { halt, changes, .. } = journal.close();
    assert!(halt.is_none());
    let listed = changes.listed.iter();
    let listed: Vec<_> = listed
        .map(|change| (change.operation.source.as_str(), change.ending))
        .collect();
    let affected = Some(3);
    assert_eq!(
        listed,
        [
            ("change a", ChangeEnding::MayHaveRun),
            ("change c", ChangeEnding::Done { affected }),
            ("change d", ChangeEnding::MayHaveRun),
        ]
    );
}

#[test]
fn a_read_with_hidden_effects_counts_unless_the_run_is_read_only() {
    for (expected, listed) in [(Risk::Read, 0), (Risk::Change, 1)] {
        let mut journal = journal(expected);
        journal.admit(&operation("hidden a"));
        assert_eq!(journal.close().changes.listed.len(), listed);
    }
}

#[test]
fn long_lists_and_sources_are_cut() {
    let mut journal = journal(Risk::Change);
    let long = operation(&format!("change {}", "é".repeat(5000)));
    for _ in 0..103 {
        journal.admit(&long);
    }
    let changes = journal.close().changes;
    assert_eq!((changes.listed.len(), changes.more), (100, 3));
    assert!(changes.listed[0].operation.source.len() <= 1024);
}

#[test]
fn the_first_reason_to_stop_stays_and_an_end_is_final() {
    let mut journal = journal(Risk::Read);
    assert!(!journal.lets_nothing_through());
    journal.halt(Halt::Denied(DenyReason::Paused));
    journal.halt(Halt::TimedOut(Duration::from_secs(1)));
    assert!(journal.lets_nothing_through());
    let halt = journal.close().halt;
    assert!(matches!(halt, Some(Halt::Denied(DenyReason::Paused))));
    assert!(journal.lets_nothing_through());

    let mut ended = self::journal(Risk::Read);
    ended.close();
    assert!(ended.lets_nothing_through());
}

fn agent(last_used_at: OffsetDateTime) -> Agent {
    Agent {
        id: AgentId::generate(),
        name: "agent".to_owned(),
        identity: verified("a"),
        signer: None,
        created_at: NOW,
        last_used_at,
        blocked: false,
        connections: BTreeSet::new(),
    }
}

#[test]
fn an_agent_lapses_when_it_is_not_used() {
    let moment = TimeSpan::nanoseconds(1);
    for (identity, lasts) in [
        (verified("a"), TimeSpan::days(90)),
        (unverified(1), TimeSpan::days(30)),
    ] {
        let agents = [Agent {
            identity: identity.clone(),
            ..agent(NOW)
        }];
        let found = |now| find_agent(&agents, (&identity, now)).is_some();
        assert!(found(NOW + lasts - moment));
        assert!(!found(NOW + lasts));
    }
}

#[test]
fn a_block_neither_lapses_nor_hides_behind_another_row() {
    let blocked = Agent {
        blocked: true,
        ..agent(NOW)
    };
    let agents = [blocked, agent(NOW + TimeSpan::days(399))];
    let now = NOW + TimeSpan::days(400);
    let found = find_agent(&agents, (&verified("a"), now)).unwrap();
    assert!(found.blocked);
    assert!(find_agent(&agents, (&verified("b"), now)).is_none());
}

/// The limits on one result and on all that are kept count the same.
#[test]
fn nothing_is_too_small_to_count() {
    let many = 100_000;
    let events: [fn(&mut Collector); 5] = [
        |it| it.print(String::new()),
        |it| it.notice(String::new()),
        |it| it.columns(vec![]),
        |it| it.rows(vec![vec![]]),
        |it| it.value((String::new(), Value::Null)),
    ];
    for event in events {
        let mut collector = Collector::default();
        for _ in 0..many {
            event(&mut collector);
        }
        let summary = RunSummary {
            returned: 0,
            truncated: false,
            took: Duration::ZERO,
        };
        let result = collector.into_result((summary, Changes::default()));
        assert!(result.truncated);
        let size = Outcome::Done(Arc::new(result)).size();
        assert!((1_000_000..1_100_000).contains(&size), "{size}");
    }
}

#[test]
fn a_value_counts_with_its_label() {
    let empty = std::mem::size_of::<NamedValue>();
    assert!(value_size(("", &Value::Null)) >= empty);
    assert!(value_size(("total", &Value::Null)) >= empty + 5);
}

#[test]
fn every_object_of_an_operation_counts() {
    let size = |objects: usize| {
        let mut needs = operation("change a");
        let empty = ObjectRef {
            kind: ObjectKind::Table,
            path: vec![],
        };
        needs.objects = vec![empty; objects];
        let changes = Changes::default();
        let needs = Box::new(needs);
        Outcome::StoppedPartWay { changes, needs }.size()
    };
    assert_eq!(
        size(1000) - size(0),
        1000 * std::mem::size_of::<ObjectRef>()
    );
}

#[test]
fn only_what_access_depends_on_makes_the_gate_look_again() {
    for (area, expected) in [
        (Area::Agents, true),
        (Area::Connections, true),
        (Area::Settings, true),
        (Area::AgentUse, false),
        (Area::History, false),
        (Area::SavedQueries, false),
        (Area::Tabs, false),
        (Area::Catalogs, false),
    ] {
        let (announce, mut changes) = broadcast::channel(4);
        announce.send(area).unwrap();
        assert_eq!(has_changed(&mut changes), expected);
    }
    let (announce, mut changes) = broadcast::channel(1);
    announce.send(Area::History).unwrap();
    announce.send(Area::History).unwrap();
    // One of the two was missed, and could have been any.
    assert!(has_changed(&mut changes));
}

#[tokio::test]
async fn a_source_without_operations_is_judged_too() {
    let scene = Scene::with(ALLOW).await;
    let (agent, hidden) = (scene.agent.id, ConnectionId::generate());
    let standing = scene.broker.desk.standing(agent, hidden).await.unwrap();
    let judgement = standing.judge_all(&Access::default(), ([], NOW));
    let reason = DenyReason::Rule(Reason::ConnectionHidden);
    assert_eq!(judgement, Judgement::Deny(reason));
}

#[tokio::test]
async fn paired_reads_require_visibility_and_obey_the_stricter_read_rule() {
    use datawicket_access::Effect;
    use datawicket_store::AccessLevels;
    let scene = Scene::with(ALLOW).await;
    let reader = scene.pair_reader().await;
    let writer = &scene.connection;
    let saved = scene.world.saved();
    let mut agent = scene.agent.clone();
    let desk = &scene.broker.desk;
    let standing = desk.standing(agent.id, writer.id).await.unwrap();
    assert!(matches!(
        standing.agent(),
        Err(DenyReason::Rule(Reason::ConnectionHidden))
    ));
    agent.connections.insert(reader.id);
    scene.save_agent(&agent).await;
    let rules = Access::default();
    for (read, expected) in [
        (
            Effect::Ask,
            Judgement::Ask(Reason::ConnectionLevel(Risk::Read)),
        ),
        (
            Effect::Deny,
            Judgement::Deny(DenyReason::Rule(Reason::ConnectionLevel(Risk::Read))),
        ),
    ] {
        saved
            .set_levels(AccessLevels {
                connection: reader.id,
                levels: datawicket_access::Levels { read, ..ALLOW },
            })
            .await
            .unwrap();
        let standing = desk.standing(agent.id, writer.id).await.unwrap();
        assert_eq!(
            standing.judge(&rules, (&operation("read a"), NOW)),
            expected
        );
        assert_eq!(
            standing.judge(&rules, (&operation("change a"), NOW)),
            Judgement::Allow
        );
    }
}

#[tokio::test]
async fn an_hour_on_the_writer_keeps_the_readers_policy() {
    use super::scene::ASK;
    use crate::{broker::Verdict, connections::Clock};
    use datawicket_access::Effect;
    use datawicket_store::AccessLevels;

    for (read, expected) in [
        (Effect::Allow, Judgement::Allow),
        (
            Effect::Ask,
            Judgement::Ask(Reason::ConnectionLevel(Risk::Read)),
        ),
        (
            Effect::Deny,
            Judgement::Deny(DenyReason::Rule(Reason::ConnectionLevel(Risk::Read))),
        ),
    ] {
        let scene = Scene::with(ASK).await;
        let reader = scene.pair_reader().await;
        let mut agent = scene.agent.clone();
        agent.connections.insert(reader.id);
        scene.save_agent(&agent).await;
        scene
            .world
            .saved()
            .set_levels(AccessLevels {
                connection: reader.id,
                levels: datawicket_access::Levels { read, ..ASK },
            })
            .await
            .unwrap();
        let call = scene.start("change orders");
        let question = scene.question().await;
        scene
            .decide((&question, Verdict::AllowChangesForAnHour))
            .await
            .unwrap();
        call.await.unwrap().unwrap().done();

        let standing = scene
            .broker
            .desk
            .standing(agent.id, scene.connection.id)
            .await
            .unwrap();
        let judge =
            |text| standing.judge(&Access::default(), (&operation(text), scene.clock.now()));
        assert_eq!(judge("change orders"), Judgement::Allow);
        assert_eq!(judge("read orders"), expected);
    }
}

#[tokio::test]
async fn a_read_only_connection_limits_an_agent_with_full_access() {
    use super::scene::READ_ONLY;
    let scene = Scene::with(ALLOW).await;
    let mut connection = scene.connection.clone();
    connection.read_only = true;
    scene
        .world
        .saved()
        .update(connection.clone())
        .await
        .unwrap();
    let rights = scene.broker.desk.rights(scene.agent.id).await.unwrap();
    assert_eq!(rights.levels(&connection), READ_ONLY);
    scene.outcome("read orders").await.done();
    for source in ["change orders", "high orders"] {
        assert!(matches!(
            scene.outcome(source).await,
            Outcome::Denied { .. }
        ));
    }
    assert_eq!(scene.database.runs().len(), 1);
    let decisions: Vec<_> = scene
        .approvals()
        .await
        .into_iter()
        .map(|it| it.decision)
        .collect();
    assert_eq!(decisions, [datawicket_store::ApprovalDecision::Denied; 2]);
}
