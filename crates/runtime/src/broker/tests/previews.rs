//! How many rows a question says that an operation matches, and whether that is still so.

use std::{sync::Arc, time::Duration};

use datawicket_core::engine::{EngineError, Matched};
use tokio::time::sleep;

use super::scene::{ALLOW, ASK, CAREFUL, Scene};
use crate::{
    broker::{AskedOperation, Counted, Extent, OperationPreview, PendingApproval, Sample, Verdict},
    connections::tests::world::{direct, eventually, finish, person, request, soon},
};

const RUN: Verdict = Verdict::RunOnce;

#[tokio::test]
async fn a_read_that_may_do_more_makes_the_next_count_unknown() {
    let scene = Scene::with(CAREFUL).await;
    let call = scene.start("hidden a\nsurprise change b");
    let question = scene.counted(2).await;
    let depends = Some((Matched::DependsOnEarlier, 0));
    assert_eq!(shown(&question)[1], depends);
    call.abort();
}

impl Scene {
    async fn counted(&self, many: usize) -> Arc<PendingApproval> {
        let is_counted = |asked: &&AskedOperation| asked.preview != OperationPreview::Awaited;
        let has_many = |all: &Vec<Arc<PendingApproval>>| {
            all.first()
                .is_some_and(|it| it.operations.iter().filter(is_counted).count() >= many)
        };
        let mut waiting = self.broker.approvals();
        let waiting = soon(waiting.wait_for(has_many)).await;
        Arc::clone(&waiting.unwrap()[0])
    }
}

/// How many match and how many rows are shown, or nothing for what was not counted.
fn shown(question: &PendingApproval) -> Vec<Option<(Matched, usize)>> {
    let operations = question.operations.iter();
    operations
        .map(|asked| match &asked.preview {
            OperationPreview::Ready(Counted { preview, .. }) => {
                Some((preview.matched, preview.sample.len()))
            }
            OperationPreview::NotCounted => None,
            OperationPreview::Awaited
            | OperationPreview::OutOfDate(_)
            | OperationPreview::Failed(_) => {
                panic!("not counted: {asked:?}")
            }
        })
        .collect()
}

#[tokio::test]
async fn previews_only_read_and_never_too_much() {
    let scene = Scene::with(ASK).await;
    let sources = ["read a", "read b", "read c", "change d", "change e"];
    let call = scene.start(&sources.join("\n"));
    let question = scene.counted(5).await;
    assert!(scene.database.sent().is_empty());
    let exactly = |rows| Some((Matched::Exact(3), rows));
    let depends = Some((Matched::DependsOnEarlier, 0));
    assert_eq!(
        shown(&question),
        [exactly(1), exactly(0), exactly(0), exactly(1), depends]
    );
    // A sample that was left out is not one of a change that matches nothing.
    let samples = [
        Sample::Shown,
        Sample::TooLarge,
        Sample::TooLarge,
        Sample::Shown,
    ];
    let kept: Vec<_> = question
        .operations
        .iter()
        .map(|asked| ready(asked).unwrap().sample)
        .collect();
    assert_eq!(kept[..4], samples);
    call.abort();
}

#[tokio::test]
async fn ten_operations_are_counted_and_none_is_missing() {
    let scene = Scene::with(ASK).await;
    let call = scene.start(&"read a\n".repeat(12));
    let question = scene.counted(12).await;
    let counted: Vec<_> = shown(&question).iter().map(Option::is_some).collect();
    assert_eq!(counted, [[true; 10].as_slice(), &[false; 2]].concat());
    assert_eq!(scene.database.previewed.lock().unwrap().len(), 10);
    call.abort();
}

/// Counts of them could be wrong in any way: a script can run them often, or in another order.
#[tokio::test]
async fn only_the_whole_of_a_script_is_counted() {
    let scene = Scene::with(ASK).await;
    let call = scene.start("high a\nread b\nchange c\nsurprise read d");
    let question = scene.counted(3).await;
    assert_eq!(shown(&question), [Some((Matched::Exact(3), 1)), None, None]);
    let extents: Vec<_> = question.operations.iter().map(|it| it.extent).collect();
    assert_eq!(extents, [Extent::Whole, Extent::Named, Extent::Named]);
    assert_eq!(*scene.database.previewed.lock().unwrap(), ["high a"]);
    call.abort();
}

#[tokio::test]
async fn a_count_is_for_the_database_that_the_run_uses() {
    let scene = Scene::with(ASK).await;
    let call = scene.start("change a\nread b");
    let question = scene.counted(2).await;
    scene.decide((&question, RUN)).await.unwrap();
    soon(call).await.unwrap().unwrap().done();
    assert_eq!(
        *scene.database.databases.lock().unwrap(),
        [None, None, None]
    );
}

#[tokio::test]
async fn an_operation_that_was_cut_says_so_and_is_not_counted() {
    let scene = Scene::with(ALLOW).await;
    let long = "x".repeat(70 * 1024);
    let call = scene.start(&format!("read a\nsurprise change {long}"));
    let question = scene.counted(2).await;
    assert_eq!(shown(&question)[1], None);
    let extents: Vec<_> = question.operations.iter().map(|it| it.extent).collect();
    assert_eq!(extents, [Extent::Whole, Extent::Cut]);
    assert_eq!(*scene.database.previewed.lock().unwrap(), ["read a"]);
    call.abort();
}

#[tokio::test]
async fn the_question_is_there_before_anything_is_counted() {
    let scene = Scene::with(ASK).await;
    scene.database.shows.send_replace(0);
    let call = scene.start("read a\nread b");
    let question = scene.question().await;
    let previews: Vec<_> = question.operations.iter().map(|it| &it.preview).collect();
    assert_eq!(previews, [&OperationPreview::Awaited; 2]);

    scene.database.shows.send_replace(1);
    let question = scene.counted(1).await;
    assert_eq!(question.operations[1].preview, OperationPreview::Awaited);
    // The person does not have to wait for the rest.
    scene.decide((&question, RUN)).await.unwrap();
    soon(call).await.unwrap().unwrap().done();
    eventually(|| scene.database.shows.receiver_count() == 0).await;
}

#[tokio::test(start_paused = true)]
async fn previews_have_five_seconds_together() {
    let scene = Scene::with(ASK).await;
    scene.database.shows.send_replace(0);
    let started = scene.world.elapsed();
    let call = scene.start("change a\nchange b");
    let question = scene.counted(2).await;
    assert_eq!(scene.world.elapsed() - started, Duration::from_secs(5));
    let limit = Duration::from_secs(5);
    let too_late = OperationPreview::Failed(EngineError::TimedOut(limit));
    let previews: Vec<_> = question.operations.iter().map(|it| &it.preview).collect();
    assert_eq!(previews, [&too_late; 2]);
    call.abort();
}

fn ready(asked: &AskedOperation) -> Option<&Counted> {
    match &asked.preview {
        OperationPreview::Ready(counted) => Some(counted),
        OperationPreview::Awaited
        | OperationPreview::OutOfDate(_)
        | OperationPreview::Failed(_)
        | OperationPreview::NotCounted => None,
    }
}

#[tokio::test]
async fn reads_in_front_do_not_use_up_the_previews() {
    let scene = Scene::with(ASK).await;
    let call = scene.start(&format!("{}change b", "read a\n".repeat(12)));
    let question = scene.counted(13).await;
    assert_eq!(scene.database.previewed.lock().unwrap()[0], "change b");
    let counted: Vec<_> = shown(&question).iter().map(Option::is_some).collect();
    assert_eq!(
        counted,
        [[true; 9].as_slice(), &[false; 3], &[true]].concat()
    );
    call.abort();
}

#[tokio::test]
async fn a_question_says_whether_its_operations_are_a_guess() {
    for (source, is_complete) in [
        ("read a\nhigh b", true),
        ("high a\nsurprise read b", false),
        // Asked about in the middle of a run.
        ("read a\nsurprise high b", false),
    ] {
        let scene = Scene::with(CAREFUL).await;
        let call = scene.start(source);
        assert_eq!(scene.question().await.complete, is_complete, "{source}");
        call.abort();
    }
}

fn is_out_of_date(question: &PendingApproval) -> bool {
    matches!(
        question.operations[0].preview,
        OperationPreview::OutOfDate(_)
    )
}

impl Scene {
    async fn goes_out_of_date(&self) {
        let mut waiting = self.broker.approvals();
        let is_so = |all: &Vec<Arc<PendingApproval>>| all.iter().all(|it| is_out_of_date(it));
        drop(soon(waiting.wait_for(is_so)).await.unwrap());
    }

    async fn person_runs(&self, source: &str) {
        let session = self.world.open(person(self.connection.id)).await.unwrap();
        finish(&session, request(source)).await.unwrap();
    }
}

#[tokio::test(start_paused = true)]
async fn a_change_on_the_connection_makes_every_count_on_it_old() {
    for by_the_person in [true, false] {
        // Changes run, and High is asked.
        let scene = Scene::new().await;
        let calls = [scene.start("high a"), scene.start("high b")];
        let mut waiting = scene.broker.approvals();
        let is_counted = |it: &Arc<PendingApproval>| {
            matches!(it.operations[0].preview, OperationPreview::Ready(_))
        };
        let both = |all: &Vec<Arc<PendingApproval>>| all.len() == 2 && all.iter().all(is_counted);
        drop(soon(waiting.wait_for(both)).await.unwrap());

        scene.outcome("read carts").await.done();
        scene.settles().await;
        assert!(both(&scene.broker.approvals().borrow()));

        match by_the_person {
            true => scene.person_runs("change carts").await,
            false => drop(scene.outcome("change carts").await.done()),
        }
        scene.goes_out_of_date().await;
        for call in calls {
            call.abort();
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_change_elsewhere_leaves_the_count_as_it_is() {
    let scene = Scene::new().await;
    let call = scene.start("high a");
    scene.counted(1).await;
    let key = scene.world.save(direct()).await;
    let session = scene.world.open(key).await.unwrap();
    finish(&session, request("change carts")).await.unwrap();
    scene.settles().await;
    assert!(!is_out_of_date(&*scene.question().await));
    call.abort();
}

#[tokio::test(start_paused = true)]
async fn a_count_that_arrives_after_a_change_is_old_too() {
    let scene = Scene::new().await;
    scene.database.shows.send_replace(0);
    let call = scene.start("high a");
    scene.question().await;
    scene.settles().await;
    scene.outcome("change carts").await.done();
    scene.settles().await;
    scene.database.shows.send_replace(1);
    scene.goes_out_of_date().await;
    call.abort();
}

#[tokio::test(start_paused = true)]
async fn a_count_says_when_it_began() {
    let scene = Scene::with(ASK).await;
    scene.database.shows.send_replace(0);
    let call = scene.start("read a\nread b");
    let asked_at = scene.question().await.asked_at;
    sleep(Duration::from_secs(2)).await;
    scene.database.shows.send_replace(2);
    let question = scene.counted(2).await;
    let counted = question.operations.iter().filter_map(ready);
    let began = counted.map(|counted| counted.at - asked_at);
    let began: Vec<_> = began.collect();
    assert_eq!(began, [time::Duration::ZERO, time::Duration::seconds(2)]);
    call.abort();
}
