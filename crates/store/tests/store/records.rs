use datawicket_core::{
    catalog::{ObjectKind, ObjectRef},
    connection::{Connection, ConnectionId, EngineId, RequestId, TabId},
    operation::Risk,
};
use datawicket_store::{
    Agents, Approval, ApprovalDecision, Catalog, Catalogs, Connections, EditedQuery, History,
    HistoryEntry, HistoryFilter, QueryName, RanBy, RanByFilter, RunOutcome, SavedField,
    SavedObject, SavedQueries, SavedQuery, SavedQueryId, Setting, SettingKey, Settings, StoreError,
    Tab, TabChange, TabKind, Tabs,
};
use time::{Duration, OffsetDateTime, UtcOffset};
use uuid::Uuid;

use crate::support::{NOW, TestStore, agent, agent_id, connection, connection_id};

pub fn entry(source: &str) -> HistoryEntry {
    HistoryEntry {
        connection: connection_id(1),
        agent: None,
        database: Some("activity".into()),
        source: source.into(),
        started_at: NOW,
        took: std::time::Duration::from_millis(42),
        rows: 10,
        outcome: RunOutcome::Succeeded,
        may_have_changed: false,
    }
}

pub fn tab(connection: Option<ConnectionId>) -> Tab<Vec<u32>> {
    Tab {
        id: TabId(Uuid::from_u128(1)),
        position: 0,
        connection,
        kind: TabKind("console".into()),
        text: "select 1".into(),
        state: vec![7, 9],
    }
}

pub fn query(connection: Option<ConnectionId>) -> SavedQuery {
    SavedQuery {
        id: SavedQueryId(Uuid::from_u128(1)),
        connection,
        database: Some("activity".into()),
        name: "Revenue".into(),
        source: "select sum(total) from orders".into(),
        updated_at: NOW,
    }
}

pub fn approval(number: u128, decided_at: OffsetDateTime) -> Approval {
    Approval {
        id: RequestId(Uuid::from_u128(number)),
        agent: agent_id(1),
        connection: connection_id(1),
        source: "update orders set status = 'paid' where id = 1".into(),
        reason: "fix a stuck order".into(),
        risk: Risk::Change,
        asked_at: NOW,
        decided_at,
        decision: ApprovalDecision::Approved,
    }
}

pub fn catalog(number: u128, table: &str) -> Catalog {
    Catalog {
        connection: connection_id(number),
        objects: vec![SavedObject {
            object: ObjectRef {
                kind: ObjectKind::Table,
                path: ["shop", "public", table].map(String::from).to_vec(),
            },
            fields: vec![SavedField {
                path: vec!["total".into()],
                types: vec!["numeric".into()],
            }],
        }],
        fetched_at: NOW,
    }
}

/// Repeats the only entry of an owner until there are this many.
fn fill(test: &TestStore, (table, owner, count): (&str, &str, u32)) {
    let own = format!("(select * from {table} where agent_id is {owner} limit 1)");
    let columns = match table {
        "history" => {
            "null, connection_id, agent_id, source, started_at, took_ms, rows, outcome,
             may_have_changed, database"
        }
        _ => {
            "printf('00000000-0000-0000-0001-%012d', n), agent_id, connection_id, source, reason,
             risk, asked_at, decided_at, decision"
        }
    };
    test.execute(&format!(
        "with recursive filler (n) as
             (select 1 union all select n + 1 from filler where n < {})
         insert into {table} select {columns} from filler, {own}",
        count - 1
    ));
}

fn by_agent(source: &str) -> HistoryEntry {
    HistoryEntry {
        agent: Some(agent_id(1)),
        ..entry(source)
    }
}

#[tokio::test]
async fn each_owner_keeps_ten_thousand_entries() {
    let test = TestStore::new().await;
    let history = History::new(test.store.clone());
    history.record(by_agent("agent")).await.unwrap();
    history.record(entry("person")).await.unwrap();
    history.record(by_agent("agent")).await.unwrap();
    fill(&test, ("history", "not null", 9_999));
    assert_eq!(history.load().await.unwrap().len(), 10_001);

    history.record(by_agent("newest")).await.unwrap();
    let entries = history.load().await.unwrap();
    assert_eq!(entries.len(), 10_001);
    assert!(entries.first() == Some(&by_agent("newest")));
    // The first of the agent's went, and not the older one of the person.
    assert!(entries.last() == Some(&entry("person")));

    history.record(entry("person")).await.unwrap();
    assert_eq!(history.load().await.unwrap().len(), 10_002);
}

#[tokio::test]
async fn long_entries_leave_sooner_but_the_newest_stays() {
    let test = TestStore::new().await;
    let history = History::new(test.store.clone());
    let megabytes = |count: usize| "é".repeat(count * 512 * 1024);
    history.record(entry("person")).await.unwrap();
    for _ in 0..4 {
        history.record(by_agent(&megabytes(10))).await.unwrap();
    }
    assert_eq!(history.load().await.unwrap().len(), 4);
    history.record(by_agent(&megabytes(40))).await.unwrap();
    let entries = history.load().await.unwrap();
    assert_eq!(entries.len(), 2);
    assert!(entries[0].source.len() == 40 * 1024 * 1024);
}

#[tokio::test]
async fn each_agent_keeps_its_newest_approvals() {
    let test = TestStore::new().await;
    let history = History::new(test.store.clone());
    let later = |seconds| NOW + Duration::seconds(seconds);
    let other = Approval {
        agent: agent_id(2),
        ..approval(1, NOW)
    };
    history.record_approval(other.clone()).await.unwrap();
    history.record_approval(approval(2, NOW)).await.unwrap();
    history
        .record_approval(approval(3, later(1)))
        .await
        .unwrap();
    fill(&test, ("approvals", &format!("'{}'", agent_id(1).0), 9_999));
    assert_eq!(history.load_approvals(NOW).await.unwrap().len(), 10_001);

    let newest = approval(4, later(2));
    history.record_approval(newest.clone()).await.unwrap();
    let approvals = history.load_approvals(NOW).await.unwrap();
    assert_eq!(approvals.len(), 10_001);
    assert!(approvals.first() == Some(&newest));
    assert!(approvals.contains(&other));

    let long = |number| Approval {
        source: "x".repeat(12 * 1024 * 1024),
        reason: "x".repeat(8 * 1024 * 1024),
        ..approval(number, later(3))
    };
    history.record_approval(long(5)).await.unwrap();
    history.record_approval(long(6)).await.unwrap();
    let approvals = history.load_approvals(NOW).await.unwrap();
    let ids: Vec<_> = approvals.iter().map(|approval| approval.id).collect();
    assert_eq!(ids, [long(6).id, other.id]);
}

const MEGABYTE: usize = 1024 * 1024;

#[tokio::test]
async fn reads_do_not_push_out_a_change() {
    let test = TestStore::new().await;
    let history = History::new(test.store.clone());
    let change = HistoryEntry {
        may_have_changed: true,
        ..by_agent("delete from orders")
    };
    history.record(change.clone()).await.unwrap();
    for _ in 0..33 {
        let read = by_agent(&"x".repeat(MEGABYTE));
        history.record(read).await.unwrap();
    }
    let entries = history.load().await.unwrap();
    assert_eq!(entries.len(), 33);
    assert!(entries.last() == Some(&change));
}

#[tokio::test]
async fn denials_and_expiries_do_not_push_out_an_answer() {
    use ApprovalDecision::{Approved, ApprovedForAnHour, Denied, Expired, Rejected};
    let test = TestStore::new().await;
    let history = History::new(test.store.clone());
    let answers = [Approved, ApprovedForAnHour, Rejected];
    for (number, decision) in (1..).zip(answers) {
        let answer = approval(number, NOW);
        let answer = Approval { decision, ..answer };
        history.record_approval(answer).await.unwrap();
    }
    for number in 10..50 {
        let flood = Approval {
            source: "x".repeat(MEGABYTE),
            decision: [Denied, Expired][usize::from(number % 2 == 0)],
            ..approval(number, NOW + Duration::HOUR)
        };
        history.record_approval(flood).await.unwrap();
    }
    let approvals = history.load_approvals(NOW).await.unwrap();
    assert_eq!(approvals.len(), 31 + answers.len());
    let kept = approvals.iter().rev().map(|approval| approval.decision);
    assert_eq!(kept.take(answers.len()).collect::<Vec<_>>(), answers);
}

const EVERY_RUN: HistoryFilter = HistoryFilter {
    words: vec![],
    connection: None,
    ran_by: RanByFilter::Anyone,
    outcome: None,
};

/// Two of yours, one of an agent and one of an agent that is gone.
async fn four_runs(test: &TestStore) -> History {
    let history = History::new(test.store.clone());
    let agents = Agents::new(test.store.clone());
    agents.save(agent(1, &[])).await.unwrap();
    let by = |number| Some(agent_id(number));
    for run in [
        entry("select * from Orders"),
        HistoryEntry {
            connection: connection_id(2),
            outcome: RunOutcome::Failed,
            ..entry("select 100%\nfrom orders")
        },
        HistoryEntry {
            agent: by(1),
            ..entry("select from carts")
        },
        HistoryEntry {
            agent: by(2),
            ..entry("select from users")
        },
    ] {
        history.record(run).await.unwrap();
    }
    history
}

#[tokio::test]
async fn runs_are_listed_by_text_place_person_and_outcome() {
    let test = TestStore::new().await;
    let history = four_runs(&test).await;
    let words = |words: &[&str]| HistoryFilter {
        words: words.iter().map(|word| (*word).to_owned()).collect(),
        ..EVERY_RUN
    };
    let ran_by = |ran_by| HistoryFilter {
        ran_by,
        ..EVERY_RUN
    };
    for (filter, expected) in [
        (EVERY_RUN, &["users", "carts", "100%", "Orders"][..]),
        (words(&["ORDERS"]), &["100%", "Orders"]),
        (words(&["orders", "select", "%"]), &["100%"]),
        (words(&["orders", "carts"]), &[]),
        (ran_by(RanByFilter::You), &["100%", "Orders"]),
        (ran_by(RanByFilter::Agents), &["users", "carts"]),
        (
            HistoryFilter {
                connection: Some(connection_id(2)),
                ..EVERY_RUN
            },
            &["100%"],
        ),
        (
            HistoryFilter {
                outcome: Some(RunOutcome::Succeeded),
                ..words(&["orders"])
            },
            &["Orders"],
        ),
    ] {
        let listed = history.list(filter).await.unwrap();
        assert_eq!(listed.len(), expected.len());
        for (run, part) in listed.iter().zip(expected) {
            assert!(run.excerpt.contains(part), "{part}");
        }
    }
}

#[tokio::test]
async fn your_runs_have_each_text_once_for_each_connection() {
    let test = TestStore::new().await;
    let history = four_runs(&test).await;
    let long = |end| entry(&format!("select '{}' {end}", "a".repeat(500)));
    let elsewhere = HistoryEntry {
        connection: connection_id(2),
        ..entry("select * from Orders")
    };
    let runs = [long("paid"), long("late"), elsewhere, long("paid")];
    for run in runs.clone() {
        history.record(run).await.unwrap();
    }
    let mut listed = Vec::new();
    for run in history.list_yours().await.unwrap() {
        assert_eq!(run.ran_by, RanBy::You);
        listed.push(history.find(run.id).await.unwrap());
    }
    let [_, late, elsewhere, paid] = runs;
    assert!(listed[..3] == [paid, elsewhere, late]);
    assert_eq!(listed.len(), 5);
    assert_eq!(listed[3].outcome, RunOutcome::Failed);
    assert!(listed[4] == entry("select * from Orders"));
}

#[tokio::test]
async fn a_listed_run_says_who_ran_it() {
    let test = TestStore::new().await;
    let runs = four_runs(&test).await.list(EVERY_RUN).await.unwrap();
    let ran_by: Vec<_> = runs.into_iter().map(|run| run.ran_by).collect();
    let claude = RanBy::Agent("Claude Code".to_owned());
    assert_eq!(
        ran_by,
        [RanBy::DeletedAgent, claude, RanBy::You, RanBy::You]
    );
}

#[tokio::test]
async fn a_list_has_the_start_of_a_text_and_the_run_all_of_it() {
    let test = TestStore::new().await;
    let history = History::new(test.store.clone());
    let source = format!("select '{}' from orders", "é".repeat(5_000));
    history.record(entry(&source)).await.unwrap();
    let filter = HistoryFilter {
        words: vec!["orders".to_owned()],
        ..EVERY_RUN
    };
    let [run] = &history.list(filter).await.unwrap()[..] else {
        panic!("not one run");
    };
    assert!(run.excerpt.chars().count() < 1_000);
    assert!(source.starts_with(&run.excerpt));
    assert_eq!(history.find(run.id).await.unwrap().source, source);

    test.execute("delete from history");
    let gone = history.find(run.id).await;
    assert!(matches!(gone, Err(StoreError::NotFound)));
}

#[tokio::test]
async fn recent_sources_are_only_what_the_user_ran_on_that_connection() {
    let test = TestStore::new().await;
    let history = History::new(test.store.clone());
    let by_agent = HistoryEntry {
        agent: Some(agent_id(1)),
        ..entry("agent")
    };
    let elsewhere = HistoryEntry {
        connection: connection_id(2),
        ..entry("elsewhere")
    };
    let long = entry(&"é".repeat(20_000));
    for entry in [entry("first"), by_agent, elsewhere, long, entry("last")] {
        history.record(entry).await.unwrap();
    }
    let sources = history.load_recent_sources(connection_id(1)).await.unwrap();
    assert_eq!(sources, ["last", &"é".repeat(10_000), "first"]);
}

#[tokio::test]
async fn every_outcome_comes_back_as_it_was_saved() {
    let test = TestStore::new().await;
    let history = History::new(test.store.clone());
    for outcome in [
        RunOutcome::Succeeded,
        RunOutcome::Failed,
        RunOutcome::Cancelled,
        RunOutcome::Refused,
        RunOutcome::Lost,
    ] {
        let saved = HistoryEntry {
            outcome,
            ..entry("select 1")
        };
        history.record(saved.clone()).await.unwrap();
        assert!(history.load().await.unwrap().first() == Some(&saved));
    }
}

#[tokio::test]
async fn deleting_a_connection_keeps_text_and_history() {
    let test = TestStore::new().await;
    let connections = Connections::new(test.store.clone());
    let (history, tabs) = (
        History::new(test.store.clone()),
        Tabs::new(test.store.clone()),
    );
    let queries = SavedQueries::new(test.store.clone());
    let id = connection_id(1);
    connections.create(connection(1)).await.unwrap();
    let by_agent = HistoryEntry {
        agent: Some(agent_id(1)),
        ..entry("select 1")
    };
    history.record(by_agent.clone()).await.unwrap();
    tabs.apply(vec![TabChange::Save(tab(Some(id)))])
        .await
        .unwrap();
    queries.add(query(Some(id))).await.unwrap();

    connections.delete(id).await.unwrap();
    assert!(history.load().await.unwrap() == [by_agent]);
    assert!(tabs.load().await.unwrap().tabs == [tab(None)]);
    assert!(queries.load().await.unwrap() == [query(None)]);
}

#[tokio::test]
async fn approvals_load_from_an_exact_time_in_any_offset() {
    let test = TestStore::new().await;
    let history = History::new(test.store.clone());
    let west = UtcOffset::from_hms(-8, 0, 0).unwrap();
    let cutoff = NOW + Duration::milliseconds(500);
    let after = approval(1, cutoff.to_offset(west));
    let before = approval(2, cutoff - Duration::NANOSECOND);
    for approval in [&after, &before] {
        history.record_approval(approval.clone()).await.unwrap();
    }
    assert!(history.load_approvals(NOW).await.unwrap() == [after.clone(), before]);
    assert!(history.load_approvals(cutoff).await.unwrap() == [after]);
}

#[tokio::test]
async fn every_decision_comes_back_as_it_was_saved() {
    let test = TestStore::new().await;
    let history = History::new(test.store.clone());
    for (number, decision) in (1..).zip([
        ApprovalDecision::Approved,
        ApprovalDecision::ApprovedForAnHour,
        ApprovalDecision::Rejected,
        ApprovalDecision::Expired,
        ApprovalDecision::Denied,
    ]) {
        let saved = Approval {
            decision,
            ..approval(number, NOW)
        };
        history.record_approval(saved.clone()).await.unwrap();
        assert!(history.load_approvals(NOW).await.unwrap().first() == Some(&saved));
    }
}

#[tokio::test]
async fn saving_again_replaces() {
    let test = TestStore::new().await;
    let tabs = Tabs::new(test.store.clone());
    let typed = Tab {
        text: "select 2".into(),
        ..tab(None)
    };
    tabs.apply(vec![TabChange::Save(tab(None))]).await.unwrap();
    tabs.apply(vec![TabChange::Save(typed.clone())])
        .await
        .unwrap();
    assert!(tabs.load().await.unwrap().tabs == [typed]);

    tabs.apply(vec![TabChange::<Vec<u32>>::Delete(tab(None).id)])
        .await
        .unwrap();
    assert!(tabs.load::<Vec<u32>>().await.unwrap().tabs.is_empty());
}

#[tokio::test]
async fn a_query_keeps_what_was_not_changed() {
    let test = TestStore::new().await;
    let connections = Connections::new(test.store.clone());
    connections.create(connection(1)).await.unwrap();
    let queries = SavedQueries::new(test.store.clone());
    let id = query(None).id;
    queries.add(query(None)).await.unwrap();
    let name = QueryName {
        name: "Revenue by country".to_owned(),
        connection: Some(connection_id(1)),
    };
    queries.rename(id, name.clone()).await.unwrap();
    let renamed = SavedQuery {
        name: name.name.clone(),
        connection: name.connection,
        ..query(None)
    };
    assert!(queries.load().await.unwrap() == [renamed.clone()]);

    let later = NOW + Duration::hours(1);
    let edited = |number| EditedQuery {
        source: "select 2".to_owned(),
        connection: Some(connection_id(number)),
        database: Some(format!("shop_{number}")),
        updated_at: later,
    };
    let saved = SavedQuery {
        source: "select 2".to_owned(),
        database: Some("shop_1".to_owned()),
        updated_at: later,
        ..renamed
    };
    for on in [1, 2] {
        queries.save_source(id, edited(on)).await.unwrap();
        assert!(queries.load().await.unwrap() == [saved.clone()], "{on}");
    }

    queries.delete(id).await.unwrap();
    assert!(queries.load().await.unwrap().is_empty());
    let changes = [
        queries.rename(id, name).await,
        queries.save_source(id, edited(1)).await,
    ];
    assert!(
        changes
            .iter()
            .all(|it| matches!(it, Err(StoreError::NotFound)))
    );
}

#[tokio::test]
async fn tabs_are_saved_together_or_not_at_all() {
    let test = TestStore::new().await;
    let tabs = Tabs::new(test.store.clone());
    let [one, other] = [1, 2].map(|number| Tab {
        id: TabId(Uuid::from_u128(number)),
        ..tab(None)
    });
    let before = vec![one.clone(), other.clone()];
    let save_all = |all: Vec<_>| tabs.apply(all.into_iter().map(TabChange::Save).collect());
    save_all(before.clone()).await.unwrap();
    test.execute("alter table tabs add column full integer check (text <> 'too much')");
    let [edited, failing] = [(one, "select 2"), (other, "too much")].map(|(tab, text)| Tab {
        text: text.to_owned(),
        ..tab
    });
    assert!(save_all(vec![edited, failing]).await.is_err());
    assert!(tabs.load().await.unwrap().tabs == before);
}

#[tokio::test]
async fn a_tab_whose_connection_is_gone_keeps_its_text() {
    let test = TestStore::new().await;
    let tabs = Tabs::new(test.store.clone());
    let saved = tabs.apply(vec![TabChange::Save(tab(Some(connection_id(1))))]);
    saved.await.unwrap();
    assert!(tabs.load().await.unwrap().tabs == [tab(None)]);
}

#[tokio::test]
async fn each_connection_keeps_its_own_last_catalog() {
    let test = TestStore::new().await;
    let (connections, catalogs) = (
        Connections::new(test.store.clone()),
        Catalogs::new(test.store.clone()),
    );
    for number in [1, 2, 3] {
        connections.create(connection(number)).await.unwrap();
        catalogs.save(catalog(number, "orders")).await.unwrap();
    }
    catalogs.save(catalog(1, "customers")).await.unwrap();
    let of = async |number| catalogs.load(connection_id(number)).await.unwrap();
    assert_eq!(of(1).await, Some(catalog(1, "customers")));

    connections.delete(connection_id(1)).await.unwrap();
    catalogs.forget(connection_id(2)).await.unwrap();
    let left = [of(1).await, of(2).await, of(3).await];
    assert_eq!(left, [None, None, Some(catalog(3, "orders"))]);
}

#[tokio::test]
async fn settings_keep_their_type() {
    const WIDTH: SettingKey = SettingKey("sidebar_width");
    let test = TestStore::new().await;
    let settings = Settings::new(test.store.clone());
    assert_eq!(settings.load::<u32>(WIDTH).await.unwrap(), None);
    for value in [248, 300] {
        settings.save(Setting { key: WIDTH, value }).await.unwrap();
        assert_eq!(settings.load(WIDTH).await.unwrap(), Some(value));
    }
    let wrong_type = settings.load::<String>(WIDTH).await;
    assert!(matches!(wrong_type, Err(StoreError::Database(_))));
}

#[tokio::test]
async fn a_tab_that_cannot_be_read_costs_only_itself() {
    let test = TestStore::new().await;
    let tabs = Tabs::new(test.store.clone());
    let ids = [1, 2, 3, 4].map(|number| TabId(Uuid::from_u128(number)));
    for id in ids {
        tabs.apply(vec![TabChange::Save(Tab { id, ..tab(None) })])
            .await
            .unwrap();
    }
    let change = |id: TabId, change: &str| {
        test.execute(&format!("update tabs set {change} where id = '{}'", id.0));
    };
    change(ids[1], "text = cast(x'ff' as text)");
    change(ids[2], "state = 'private {'");
    change(ids[3], "id = 'private words'");

    let saved = tabs.load::<Vec<u32>>().await.unwrap();
    let without_state = Tab {
        id: ids[2],
        state: vec![],
        ..tab(None)
    };
    assert!(saved.tabs == [tab(None), without_state]);
    let unreadable: Vec<_> = saved.unreadable.iter().map(|tab| tab.id).collect();
    assert_eq!(unreadable, [Some(ids[1]), None]);
    assert!(!format!("{:?}", saved.unreadable).contains("private"));

    let again = tabs.load::<Vec<u32>>().await.unwrap();
    assert_eq!(again.unreadable.len(), 2);
}

#[tokio::test]
async fn errors_do_not_repeat_saved_json() {
    const FILTER: SettingKey = SettingKey("filter");
    let test = TestStore::new().await;
    let settings = Settings::new(test.store.clone());
    let filter = Setting {
        key: FILTER,
        value: "status = 'paid'".to_owned(),
    };
    settings.save(filter).await.unwrap();
    let error = settings.load::<Vec<u32>>(FILTER).await.unwrap_err();
    assert!(!format!("{error:?}").contains("paid"));
}

#[tokio::test]
async fn an_unknown_word_in_a_column_is_not_repeated_in_the_error() {
    let test = TestStore::new().await;
    let history = History::new(test.store.clone());
    history.record(entry("select 1")).await.unwrap();
    test.execute("update history set outcome = 'private words'");
    let Err(error) = history.load().await else {
        panic!("an unknown outcome loaded");
    };
    assert!(!format!("{error:?}").contains("private"));
}

#[tokio::test]
async fn text_ids_survive_saving_again() {
    let test = TestStore::new().await;
    let (connections, tabs) = (
        Connections::new(test.store.clone()),
        Tabs::new(test.store.clone()),
    );
    let awkward = r#"a "quoted" \ name\"#;
    let connection = Connection {
        engine: EngineId(awkward.into()),
        ..connection(1)
    };
    let tab = Tab {
        kind: TabKind(awkward.into()),
        ..tab(None)
    };
    connections.create(connection.clone()).await.unwrap();
    tabs.apply(vec![TabChange::Save(tab.clone())])
        .await
        .unwrap();
    for _ in 0..2 {
        let loaded = connections.load(connection.id).await.unwrap();
        assert_eq!(loaded.engine, connection.engine);
        connections.update(loaded).await.unwrap();

        let loaded = tabs.load::<Vec<u32>>().await.unwrap().tabs.remove(0);
        assert_eq!(loaded.kind, tab.kind);
        tabs.apply(vec![TabChange::Save(loaded)]).await.unwrap();
    }
}
