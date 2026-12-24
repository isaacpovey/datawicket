use datawicket_core::connection::{ConnectionId, Folder, FolderId};
use datawicket_store::{Item, MoveItem, RenameFolder};
use gpui::{Context, ParentElement, SharedString, Styled, Window, div};
use gpui_component::WindowExt;

use super::{
    Sidebar,
    landing::{Direction, moved_into, stepped},
    rows::RowKey,
    saved_connections::LAST,
};
use crate::{
    alert::{self, Afterwards},
    error::AppError,
};

const NEW_FOLDER: &str = "New folder";
impl Sidebar {
    pub(super) fn change(
        &self,
        work: impl Future<Output = Result<(), AppError>> + Send + 'static,
        cx: &Context<Self>,
    ) {
        let work = self.services.saved.track(work);
        let changing = self.services.bridge.run(work);
        cx.spawn(async move |_, cx| {
            let changed = changing.await.map_err(AppError::BackgroundWork).flatten();
            if let Err(error) = changed {
                cx.update(|cx| alert::show(error, Afterwards::KeepRunning, cx));
            }
        })
        .detach();
    }

    /// Named right where it appears.
    pub fn new_folder(&mut self, parent: Option<FolderId>, cx: &mut Context<Self>) {
        let folder = Folder {
            id: FolderId::generate(),
            parent,
            name: NEW_FOLDER.to_owned(),
            position: LAST,
        };
        if let Some(parent) = parent {
            self.collapsed.remove(&parent);
        }
        self.filter.clear();
        self.just_made = Some(Item::Folder(folder.id));
        let store = self.services.saved.store.clone();
        self.change(
            async move {
                let created = store.create_folder(folder).await;
                created.map_err(AppError::ConnectionsNotChanged)
            },
            cx,
        );
    }

    pub(super) fn rename_to(&self, (item, name): (Item, String), cx: &Context<Self>) {
        let saved = self.services.saved.clone();
        let work = async move {
            match item {
                Item::Folder(id) => {
                    let renamed = saved.store.rename_folder(RenameFolder { id, name }).await;
                    renamed.map_err(AppError::ConnectionsNotChanged)
                }
                Item::Connection(id) => saved.rename(id, name).await,
            }
        };
        self.change(work, cx);
    }

    pub(super) fn move_to(&self, to: Option<MoveItem>, cx: &Context<Self>) {
        let Some(to) = to else {
            return;
        };
        let store = self.services.saved.store.clone();
        let work = async move {
            let moved = store.move_to(to).await;
            moved.map_err(AppError::ConnectionsNotChanged)
        };
        self.change(work, cx);
    }

    pub(super) fn move_into(&self, (item, folder): (Item, Option<FolderId>), cx: &Context<Self>) {
        self.move_to(moved_into(self.saved(cx), (item, folder)), cx);
    }

    pub(super) fn move_one_place(&self, direction: Direction, cx: &Context<Self>) {
        let to = self
            .selected_item()
            .and_then(|item| stepped(self.saved(cx), (item, direction)));
        self.move_to(to, cx);
    }

    pub(super) fn duplicate(&self, cx: &Context<Self>) {
        if let Some(Item::Connection(id)) = self.selected_item() {
            let saved = self.services.saved.clone();
            self.change(saved.duplicate(id), cx);
        }
    }

    /// Asks first, unless nothing is lost.
    pub(super) fn delete(&self, window: &mut Window, cx: &mut Context<Self>) {
        match self.selected {
            Some(RowKey::Item(Item::Folder(id))) => self.delete_folder(id, cx),
            Some(RowKey::Item(Item::Connection(id))) => {
                let name = self.saved(cx).connection(id).map(|it| it.face.name.clone());
                if let Some(name) = name {
                    ask_before_deleting((id, name), (window, cx));
                }
            }
            Some(RowKey::ChangedOutside(id)) => {
                ask_before_deleting((id, "this connection".into()), (window, cx));
            }
            Some(RowKey::Object(..) | RowKey::Note(_)) | None => {}
        }
    }

    fn delete_folder(&self, id: FolderId, cx: &Context<Self>) {
        let store = self.services.saved.store.clone();
        let work = async move {
            let deleted = store.delete_folder(id).await;
            deleted.map_err(AppError::ConnectionsNotChanged)
        };
        self.change(work, cx);
    }
}

fn ask_before_deleting(
    (id, name): (ConnectionId, SharedString),
    (window, cx): (&mut Window, &mut Context<Sidebar>),
) {
    let sidebar = cx.entity();
    window.open_alert_dialog(cx, move |alert, _, _| {
        let sidebar = sidebar.clone();
        alert
            .title(div().min_w_0().truncate().child(format!("Delete {name}?")))
            .description("Its saved password is deleted too. The database itself stays as it is.")
            .show_cancel(true)
            .ok_text("Delete connection")
            .on_ok(move |_, _, cx| {
                sidebar.update(cx, |sidebar, cx| {
                    let saved = sidebar.services.saved.clone();
                    sidebar.change(saved.delete(id), cx);
                });
                true
            })
    });
}
