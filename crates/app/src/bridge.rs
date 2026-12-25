use std::future::Future;

use tokio::{
    runtime::Handle,
    sync::{mpsc, watch},
    task::JoinError,
};
use tokio_util::task::AbortOnDropHandle;

/// Items waiting for the UI thread before the sender has to wait.
const STREAM_BUFFER: usize = 64;

/// Runs work on Tokio and brings the results back to whoever awaits them, such as
/// a task from `cx.spawn` on the UI thread.
#[derive(Debug, Clone)]
pub struct Bridge {
    runtime: Handle,
}

impl Bridge {
    pub fn new(runtime: Handle) -> Self {
        Self { runtime }
    }

    /// Dropping the returned future cancels the work. It fails only if the work panicked.
    pub fn run<T: Send + 'static>(
        &self,
        work: impl Future<Output = T> + Send + 'static,
    ) -> AbortOnDropHandle<T> {
        AbortOnDropHandle::new(self.runtime.spawn(work))
    }

    /// Blocks the calling thread, so it is only for a time when no window is in use.
    pub fn wait_for<T>(&self, work: impl Future<Output = T>) -> T {
        self.runtime.block_on(work)
    }

    /// Starts work that sends many items. Dropping the stream cancels the work.
    pub fn stream<T, W>(&self, work: impl FnOnce(mpsc::Sender<T>) -> W) -> BridgeStream<T>
    where
        W: Future<Output = ()> + Send + 'static,
    {
        let (sender, items) = mpsc::channel(STREAM_BUFFER);
        BridgeStream {
            items,
            work: Some(self.run(work(sender))),
        }
    }

    /// What it holds now, and then every change that is still there when the UI thread gets to it.
    pub fn follow<T: Clone + Send + Sync + 'static>(
        &self,
        mut watched: watch::Receiver<T>,
    ) -> BridgeStream<T> {
        self.stream(|sender| async move {
            let mut latest = watched.borrow_and_update().clone();
            while sender.send(latest).await.is_ok() && watched.changed().await.is_ok() {
                latest = watched.borrow_and_update().clone();
            }
        })
    }
}

#[derive(Debug)]
pub struct BridgeStream<T> {
    items: mpsc::Receiver<T>,
    work: Option<AbortOnDropHandle<()>>,
}

impl<T> BridgeStream<T> {
    /// `None` at the end. An error means the work panicked, so the items are incomplete.
    pub async fn next(&mut self) -> Result<Option<T>, JoinError> {
        if let Some(item) = self.items.recv().await {
            return Ok(Some(item));
        }
        let Some(work) = &mut self.work else {
            return Ok(None);
        };
        let finished = work.await;
        self.work = None;
        finished.map(|()| None)
    }
}

#[cfg(test)]
mod tests {
    use std::{
        pin::pin,
        task::{Context, Waker},
    };

    use tokio::{runtime::Runtime, sync::oneshot};

    use super::*;

    #[test]
    fn brings_a_result_back() {
        let runtime = Runtime::new().unwrap();
        let answer = Bridge::new(runtime.handle().clone()).run(async { 42 });
        assert_eq!(gpui::block_on(answer).unwrap(), 42);
    }

    #[test]
    fn streams_more_items_than_fit_in_the_buffer_in_order() {
        let runtime = Runtime::new().unwrap();
        let mut stream = Bridge::new(runtime.handle().clone()).stream(|sender| async move {
            for number in 0..STREAM_BUFFER * 3 {
                sender.send(number).await.unwrap();
            }
        });
        let received = gpui::block_on(async {
            let mut received = Vec::new();
            while let Some(number) = stream.next().await.unwrap() {
                received.push(number);
            }
            received
        });
        assert_eq!(received, (0..STREAM_BUFFER * 3).collect::<Vec<_>>());
    }

    #[test]
    fn a_stream_cut_short_by_a_panic_is_an_error_not_an_end() {
        let runtime = Runtime::new().unwrap();
        let mut stream = Bridge::new(runtime.handle().clone())
            .stream::<u8, _>(|_sender| async { panic!("driver bug") });
        assert!(gpui::block_on(stream.next()).unwrap_err().is_panic());
    }

    #[test]
    fn a_cancelled_read_does_not_cancel_the_work() {
        let runtime = Runtime::new().unwrap();
        let (sent_everything, all_sent) = oneshot::channel();
        let (finish, may_finish) = oneshot::channel::<()>();
        let mut stream =
            Bridge::new(runtime.handle().clone()).stream::<u8, _>(|sender| async move {
                drop(sender);
                sent_everything.send(()).unwrap();
                may_finish.await.unwrap();
                panic!("driver bug");
            });
        gpui::block_on(all_sent).unwrap();

        let cancelled = pin!(stream.next()).poll(&mut Context::from_waker(Waker::noop()));
        assert!(cancelled.is_pending());
        finish.send(()).unwrap();
        assert!(gpui::block_on(stream.next()).unwrap_err().is_panic());
        assert_eq!(gpui::block_on(stream.next()).unwrap(), None);
    }

    #[test]
    fn dropping_the_result_cancels_the_work() {
        let runtime = Runtime::new().unwrap();
        let (held_by_work, dropped) = oneshot::channel::<()>();
        let work = Bridge::new(runtime.handle().clone()).run(async move {
            std::future::pending::<()>().await;
            drop(held_by_work);
        });
        drop(work);
        assert!(gpui::block_on(dropped).is_err());
    }
}
