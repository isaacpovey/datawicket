use tokio_util::{sync::CancellationToken, task::TaskTracker};

use crate::bridge::Bridge;

/// Whatever works for a tab in the background, also after that tab was closed.
#[derive(Clone, Default)]
pub struct Workers {
    quit: CancellationToken,
    running: TaskTracker,
}

impl Workers {
    /// Whoever works here has to end soon after this is cancelled.
    pub(super) fn cancellation(&self) -> CancellationToken {
        self.quit.child_token()
    }

    pub fn start(&self, bridge: &Bridge, work: impl Future<Output = ()> + Send + 'static) {
        // It outlives the tab for as long as cancelling on the server takes.
        bridge.run(self.running.track_future(work)).detach();
    }

    /// Dropped when the app quits, which waits for that. `None` then.
    pub fn until_quit<W: Future>(
        &self,
        work: W,
    ) -> impl Future<Output = Option<W::Output>> + use<W> {
        let quit = self.quit.clone().run_until_cancelled_owned(work);
        self.running.track_future(quit)
    }

    /// Cancels every run and export, and waits until the servers have heard and no part of a
    /// file is left.
    pub async fn shut_down(&self) {
        self.quit.cancel();
        self.running.close();
        self.running.wait().await;
    }
}
