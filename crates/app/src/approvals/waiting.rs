use std::sync::Arc;

use datawicket_runtime::{Broker, PendingApproval, QuestionId};
use gpui::{AsyncApp, Context, Task, WeakEntity};

use crate::{
    alert::{self, Afterwards},
    bridge::{Bridge, BridgeStream},
    error::AppError,
};

/// The questions that agents wait for an answer to, oldest first.
pub struct Waiting {
    questions: Questions,
    /// Asked for from outside the page, such as with a click on a notification.
    wanted: Option<QuestionId>,
    _questions: Task<()>,
}

type Questions = Vec<Arc<PendingApproval>>;

impl Waiting {
    pub fn new((broker, bridge): (&Broker, &Bridge), cx: &Context<Self>) -> Self {
        let questions = bridge.follow(broker.approvals());
        Self {
            questions: Vec::new(),
            wanted: None,
            _questions: cx.spawn(async move |waiting, cx| follow(questions, (waiting, cx)).await),
        }
    }

    pub fn questions(&self) -> impl ExactSizeIterator<Item = &Arc<PendingApproval>> {
        self.questions.iter()
    }

    pub fn find(&self, id: QuestionId) -> Option<&Arc<PendingApproval>> {
        self.questions().find(|question| question.id == id)
    }

    pub fn ask_for(&mut self, question: QuestionId, cx: &mut Context<Self>) {
        self.wanted = Some(question);
        cx.notify();
    }

    pub fn is_wanted(&self) -> bool {
        self.wanted.is_some()
    }

    /// The question that was asked for since the last time, if it still waits.
    pub fn take_wanted(&mut self) -> Option<Arc<PendingApproval>> {
        let wanted = self.wanted.take()?;
        self.find(wanted).cloned()
    }

    fn replace(&mut self, questions: Questions, cx: &mut Context<Self>) {
        self.questions = questions;
        cx.notify();
    }
}

async fn follow(
    mut questions: BridgeStream<Questions>,
    (waiting, cx): (WeakEntity<Waiting>, &mut AsyncApp),
) {
    loop {
        let latest = match questions.next().await {
            Ok(Some(latest)) => latest,
            Ok(None) => return,
            Err(panic) => {
                let error = AppError::BackgroundWork(panic);
                return cx.update(|cx| alert::show(error, Afterwards::KeepRunning, cx));
            }
        };
        let replaced = waiting.update(cx, |waiting, cx| waiting.replace(latest, cx));
        if replaced.is_err() {
            return;
        }
    }
}
