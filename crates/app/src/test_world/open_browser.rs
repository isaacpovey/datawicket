use std::{future, sync::Arc};

use crate::services::SignInToAws;

/// Stands for `aws sso login` while nobody finishes in the browser.
#[derive(Default)]
pub struct OpenBrowser(Arc<()>);

impl OpenBrowser {
    pub fn sign_in(&self) -> SignInToAws {
        let browser = Arc::downgrade(&self.0);
        Arc::new(move |_| {
            let waits = browser.upgrade();
            Box::pin(async move {
                let _waits = waits;
                future::pending().await
            })
        })
    }

    /// The commands that have not ended.
    pub fn waiting(&self) -> usize {
        Arc::strong_count(&self.0) - 1
    }
}
