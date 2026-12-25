use datawicket_core::connection::ConnectionId;
use datawicket_store::Item;
use gpui::Context;

use super::{
    Sidebar,
    link::{SignIn, Work},
};
use crate::console::sentence;

impl Sidebar {
    /// In the browser. Opens the connection afterwards.
    pub(super) fn sign_in_to_aws(
        &mut self,
        (id, profile): (ConnectionId, String),
        cx: &mut Context<Self>,
    ) {
        let Some(link) = self.links.get_mut(&id) else {
            return;
        };
        link.sign_in = SignIn::Waiting;
        let signing_in = self
            .services
            .bridge
            .run((self.services.sign_in_to_aws)(profile));
        link.work = Some(Work::new(cx.spawn(async move |sidebar, cx| {
            let reason = match signing_in.await {
                Ok(Ok(())) => {
                    return sidebar
                        .update(cx, |sidebar, cx| sidebar.open(id, cx))
                        .unwrap_or(());
                }
                Ok(Err(error)) => error.to_string(),
                Err(panic) => panic.to_string(),
            };
            sidebar
                .update(cx, |sidebar, cx| sidebar.sign_in_failed((id, &reason), cx))
                .unwrap_or(());
        })));
        self.state_changed(cx);
    }

    fn sign_in_failed(&mut self, (id, reason): (ConnectionId, &str), cx: &mut Context<Self>) {
        if let Some(link) = self.links.get_mut(&id) {
            link.sign_in = SignIn::Failed(sentence(reason).into());
            link.work = None;
        }
        self.state_changed(cx);
    }

    /// The selected connection, while it waits for the browser.
    pub(super) fn waits_for_browser(&self) -> Option<ConnectionId> {
        let Some(Item::Connection(id)) = self.selected_item() else {
            return None;
        };
        let link = self.links.get(&id)?;
        (link.sign_in == SignIn::Waiting).then_some(id)
    }
}
