use std::{path::PathBuf, sync::Arc, time::Duration};

use datawicket_core::{
    agent::{AgentIdentity, Caller},
    connection::{AgentId, ConnectionId, RequestId},
    engine::{Limits, Prepared},
    operation::Risk,
};
use time::OffsetDateTime;

use super::{database::operation, scene::verified};
use crate::{
    broker::{
        Answer, AskedOperation, DecideError, Moment, OperationPreview, Outcome, PendingApproval,
        QuestionId, StoredRequest, Verdict, WhyAsked,
        covers::Covers,
        journal::Journal,
        question::Ruling,
        requests::{Asker, Call, Ended, Requests},
    },
    connections::tests::world::direct,
};

const ASKED: OffsetDateTime = OffsetDateTime::UNIX_EPOCH;
const EXPIRED: Outcome = Outcome::Expired {
    asked: Moment::BeforeItRan,
};
const LASTS: Duration = Duration::from_mins(10);

pub fn question(risk: Risk) -> Arc<PendingApproval> {
    about((RequestId::generate(), risk))
}

fn about((id, risk): (RequestId, Risk)) -> Arc<PendingApproval> {
    let path = PathBuf::from("/usr/local/bin/agent");
    let request = StoredRequest {
        id,
        agent: AgentId::generate(),
        caller: Caller {
            identity: AgentIdentity::Unverified {
                path: path.clone(),
                code_hash: vec![],
                script: None,
            },
            name: "agent".to_owned(),
            signer: None,
            path,
            started_by: None,
        },
        connection: direct(),
        reader: None,
        source: String::new(),
        reason: String::new(),
        limits: Limits {
            rows: 1.try_into().unwrap(),
            bytes: None,
            time: Duration::ZERO,
        },
        asked_at: ASKED,
    };
    Arc::new(PendingApproval {
        id: QuestionId(RequestId::generate()),
        request: Arc::new(request),
        operations: AskedOperation::all_of(Prepared {
            operations: vec![operation("read orders")],
            complete: true,
            on: None,
        }),
        complete: true,
        moment: Moment::BeforeItRan,
        risk,
        why: WhyAsked::MoreThanItSeemed,
        asked_at: ASKED,
        expires_at: ASKED + LASTS,
        is_out_of_date: false,
    })
}

fn reject() -> Verdict {
    Verdict::Reject { note: None }
}

#[test]
fn an_answer_counts_for_what_was_shown() {
    use Verdict::{AllowChangesForAnHour, RunOnce};
    let in_time = LASTS - Duration::from_nanos(1);
    for (risk, verdict, after, expected) in [
        (Risk::Read, RunOnce, in_time, Ruling::Run),
        (Risk::High, RunOnce, in_time, Ruling::Run),
        (
            Risk::Change,
            AllowChangesForAnHour,
            in_time,
            Ruling::RunAndGrant,
        ),
        (
            Risk::Change,
            reject(),
            in_time,
            Ruling::Reject { note: None },
        ),
        (Risk::Change, RunOnce, LASTS, Ruling::Expire),
        (Risk::Change, AllowChangesForAnHour, LASTS, Ruling::Expire),
        (Risk::Change, reject(), LASTS, Ruling::Expire),
    ] {
        let ruling = question(risk).ruling((verdict, ASKED + after));
        assert_eq!(ruling.unwrap(), expected);
    }
}

#[test]
fn an_hour_is_only_for_changes() {
    for risk in [Risk::Read, Risk::High] {
        let ruling = question(risk).ruling((Verdict::AllowChangesForAnHour, ASKED));
        assert!(matches!(ruling, Err(DecideError::OnlyForChanges)));
    }
}

#[test]
fn a_note_is_as_long_as_a_reason() {
    for (length, is_fine) in [(1000, true), (1001, false)] {
        let note = Some("é".repeat(length));
        let ruling = question(Risk::Change).ruling((Verdict::Reject { note }, ASKED));
        assert_eq!(ruling.is_ok(), is_fine);
        assert!(is_fine || matches!(ruling, Err(DecideError::NoteTooLong)));
    }
}

pub fn begin(requests: &Requests) -> (RequestId, Ended) {
    let identity = verified("com.example.agent");
    let call = requests.begin_call((&identity, Call::Active)).unwrap();
    call.into_request(Asker {
        agent: AgentId::generate(),
        connection: ConnectionId::generate(),
    })
}

/// With a question that waits.
fn requests(risk: Risk) -> (Requests, Arc<PendingApproval>) {
    let requests = Requests::new();
    let (id, _) = begin(&requests);
    let question = about((id, risk));
    requests.ask(Arc::clone(&question));
    (requests, question)
}

fn answer((question, verdict): (&PendingApproval, Verdict)) -> (Answer, OffsetDateTime) {
    let question = question.id;
    (Answer { question, verdict }, ASKED)
}

#[test]
fn nothing_can_be_answered_twice() {
    for first in [Verdict::RunOnce, Verdict::AllowChangesForAnHour, reject()] {
        let (requests, question) = requests(Risk::Change);
        requests.answer(answer((&question, first))).unwrap();
        assert!(requests.waiting().borrow().is_empty());
        let again = requests.answer(answer((&question, Verdict::RunOnce)));
        assert!(matches!(again, Err(DecideError::NotWaiting)));
        assert!(requests.take(&question).is_none());
    }
}

#[test]
fn a_refused_answer_leaves_the_question_open() {
    let (requests, question) = requests(Risk::High);
    let hour = Verdict::AllowChangesForAnHour;
    requests.answer(answer((&question, hour))).unwrap_err();
    assert_eq!(requests.waiting().borrow().len(), 1);
}

#[test]
fn an_answer_to_the_first_question_is_none_to_the_second() {
    let (requests, first) = requests(Risk::Read);
    let run = Verdict::RunOnce;
    requests.answer(answer((&first, run.clone()))).unwrap();
    let second = about((first.request.id, Risk::High));
    requests.ask(Arc::clone(&second));
    let again = requests.answer(answer((&first, run)));
    assert!(matches!(again, Err(DecideError::NotWaiting)));
    assert!(requests.take(&first).is_none());
    requests.show_preview((&first, 0, OperationPreview::NotCounted));
    assert!(Arc::ptr_eq(&requests.waiting().borrow()[0], &second));
}

#[test]
fn a_finished_request_stays_finished() {
    let (requests, question) = requests(Risk::Read);
    let id = question.request.id;
    // Not while the person is asked.
    assert!(requests.finish((id, EXPIRED, ASKED)).is_none());
    requests.take(&question).unwrap();
    let mut kept = requests.finish((id, EXPIRED, ASKED)).unwrap();
    requests.ask(about((id, Risk::Read)));
    assert!(requests.waiting().borrow().is_empty());
    let later = requests.finish((id, EXPIRED, ASKED));
    assert!(later.is_none());
    kept.mark_unchanged();
    requests.drop_results_before(ASKED);
    assert!(kept.has_changed().is_err());
}

#[test]
fn what_is_kept_of_a_run_does_not_grow_with_its_operations() {
    let mut journal = Journal::new(Covers::Approval { up_to: Risk::High });
    let change = operation("change orders");
    let kept = [100, 10_000].map(|operations| {
        for index in 0..operations {
            journal.admit(&change);
            // A script goes on after one that fails, which is never said to be done.
            journal.started((index, &change));
        }
        journal.kept()
    });
    assert_eq!(kept, [201; 2]);
}
