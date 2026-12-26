use std::time::{Duration, Instant};

use gpui::{Context, Task};
use tokio::sync::watch;
use tokio_util::sync::{CancellationToken, DropGuard};

use super::{Console, access::Access, run::Asked};

/// Showing progress for something that ends sooner would only flicker.
pub const SHOWN_AFTER: Duration = Duration::from_millis(200);
const PROGRESS_INTERVAL: Duration = Duration::from_millis(100);

/// What the tab is doing. Dropping it cancels that.
pub struct Work {
    pub kind: WorkKind,
    /// Stands still while a question waits for its answer.
    started: Option<Instant>,
    /// Runs once this has ended.
    next: Option<Asked>,
    cancel: CancellationToken,
    _cancel_when_dropped: DropGuard,
    _steps: Task<()>,
    _progress: Task<()>,
}

pub enum WorkKind {
    Run(Access),
    /// Holds the number of rows written so far.
    Export(watch::Receiver<u64>),
    SignInToAws,
}

pub struct Start {
    pub kind: WorkKind,
    pub cancel: CancellationToken,
    /// Sets the console's work back to nothing at the end.
    pub steps: Task<()>,
}

impl Work {
    pub fn start(start: Start, cx: &Context<Console>) -> Self {
        Self {
            kind: start.kind,
            started: Some(Instant::now()),
            next: None,
            _cancel_when_dropped: start.cancel.clone().drop_guard(),
            cancel: start.cancel,
            _steps: start.steps,
            _progress: cx.spawn(async move |console, cx| {
                let mut tab = Ok(());
                while tab.is_ok() {
                    cx.background_executor().timer(PROGRESS_INTERVAL).await;
                    tab = console.update(cx, |_, cx| cx.notify());
                }
            }),
        }
    }

    /// How long it has been going, once that is worth showing.
    pub fn time_to_show(&self) -> Option<Duration> {
        let time = self.started?.elapsed();
        (time >= SHOWN_AFTER).then_some(time)
    }

    pub fn wait_for_answer(&mut self) {
        self.started = None;
    }

    pub fn go_on(&mut self) {
        self.started = Some(Instant::now());
    }

    /// The rest of the work goes on, to hear from the server that it stopped.
    pub fn cancel(&mut self) {
        self.next = None;
        self.cancel.cancel();
    }

    /// Cancels this. Of several that ask, only the last one runs.
    pub fn make_way_for(&mut self, next: Asked) {
        self.cancel();
        self.next = Some(next);
    }

    pub fn into_next(self) -> Option<Asked> {
        self.next
    }

    pub fn cancellation(&self) -> CancellationToken {
        self.cancel.clone()
    }

    pub fn may_write(&self) -> bool {
        matches!(self.kind, WorkKind::Run(Access::Writable))
    }

    pub fn is_cancelling(&self) -> bool {
        self.cancel.is_cancelled()
    }

    pub fn is_export(&self) -> bool {
        matches!(self.kind, WorkKind::Export(_))
    }
}
