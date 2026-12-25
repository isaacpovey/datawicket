use std::sync::Arc;

use datawicket_core::connection::Connection;
use datawicket_runtime::{Appears, Broker, ConsentId, PendingConsent};
use gpui::{AsyncApp, Context, Task, WeakEntity};
use tokio::sync::{mpsc, watch};

use crate::{
    alert::{self, Afterwards},
    bridge::{Bridge, BridgeStream},
    error::AppError,
};

/// The program that waits to be let in.
pub struct Asking {
    broker: Broker,
    waiting: Option<Arc<PendingConsent>>,
    /// The question that the person opens when they want to answer it.
    aside: Option<ConsentId>,
    /// What the person has ticked so far, for when the question moves to another window.
    ticked: Option<(ConsentId, Vec<Connection>)>,
    _questions: Task<()>,
}

type Question = Option<Arc<PendingConsent>>;

impl Asking {
    pub fn new((broker, bridge): (&Broker, &Bridge), cx: &Context<Self>) -> Self {
        let questions = broker.consent();
        let questions = bridge.stream(|sender| forward(questions, sender));
        Self {
            broker: broker.clone(),
            waiting: None,
            aside: None,
            ticked: None,
            _questions: cx.spawn(async move |asking, cx| follow(questions, (asking, cx)).await),
        }
    }

    /// Also when the person put it aside.
    pub fn waiting(&self) -> Option<&Arc<PendingConsent>> {
        self.waiting.as_ref()
    }

    pub fn to_show(&self) -> Option<&Arc<PendingConsent>> {
        self.waiting().filter(|it| self.aside != Some(it.id))
    }

    /// Nobody is let in or blocked by this. The program goes on waiting until its time is over, and
    /// is not asked about again for a while.
    pub fn put_aside(&mut self, question: ConsentId, cx: &mut Context<Self>) {
        self.broker.put_aside(question);
        self.aside = Some(question);
        cx.notify();
    }

    pub fn ticked(&self, question: ConsentId) -> Option<&Vec<Connection>> {
        let ticked = self.ticked.as_ref().filter(|(id, _)| *id == question);
        ticked.map(|(_, ticked)| ticked)
    }

    pub fn keep_ticked(&mut self, question: ConsentId, ticked: Vec<Connection>) {
        self.ticked = Some((question, ticked));
    }

    pub fn show_again(&mut self, cx: &mut Context<Self>) {
        self.aside = None;
        cx.notify();
    }
}

async fn follow(
    mut questions: BridgeStream<Question>,
    (asking, cx): (WeakEntity<Asking>, &mut AsyncApp),
) {
    loop {
        let question = match questions.next().await {
            Ok(Some(question)) => question,
            Ok(None) => return,
            Err(panic) => {
                let error = AppError::BackgroundWork(panic);
                return cx.update(|cx| alert::show(error, Afterwards::KeepRunning, cx));
            }
        };
        let shown = asking.update(cx, |asking, cx| {
            let quiet = question
                .as_ref()
                .filter(|it| it.appears == Appears::WhenOpened);
            asking.aside = quiet.map(|it| it.id);
            asking.waiting = question;
            cx.notify();
        });
        if shown.is_err() {
            return;
        }
    }
}

async fn forward(mut questions: watch::Receiver<Question>, sender: mpsc::Sender<Question>) {
    loop {
        let question = questions.borrow_and_update().clone();
        if sender.send(question).await.is_err() || questions.changed().await.is_err() {
            return;
        }
    }
}
