use datawicket_core::connection::{ConnectionId, FolderId};
use datawicket_store::Item;
use gpui::{App, Context, Entity, SharedString, Window};
use gpui_component::menu::{PopupMenu, PopupMenuItem};

use super::{
    Sidebar,
    keys::{Delete, Duplicate, EditConnection, OpenSelected, Rename},
    landing::moved_into,
    rows::RowKey,
};
use crate::actions::{NewConnection, NewFolder, OpenStructure};

type MenuContext<'a, 'b> = (&'a mut Window, &'a mut Context<'b, PopupMenu>);

/// What can be done with the selected row.
pub fn context_menu(
    sidebar: &Entity<Sidebar>,
    menu: PopupMenu,
    (window, cx): MenuContext<'_, '_>,
) -> PopupMenu {
    let list = sidebar.read(cx).list.clone();
    let menu = menu.action_context(list);
    let selected = sidebar.read(cx).selected.clone();
    let act = |label: &'static str, action| PopupMenuItem::new(label).action(action);
    let add = |menu: PopupMenu| {
        menu.item(act("New connection", Box::new(NewConnection)))
            .item(act("New folder", Box::new(NewFolder)))
    };
    let delete = act("Delete", Box::new(Delete)).danger();
    match selected {
        Some(RowKey::Item(item @ Item::Folder(_))) => {
            let menu = add(menu).separator().item(act("Rename", Box::new(Rename)));
            move_menu((sidebar, item), menu, (window, cx))
                .separator()
                .item(delete)
        }
        Some(RowKey::Item(item @ Item::Connection(id))) => {
            let menu = menu.item(act("Edit", Box::new(EditConnection)));
            let menu = edit_reader((sidebar, id), menu, cx)
                .item(act("Rename", Box::new(Rename)))
                .item(act("Duplicate", Box::new(Duplicate)));
            move_menu((sidebar, item), menu, (window, cx))
                .separator()
                .item(delete)
        }
        Some(RowKey::ChangedOutside(_)) => menu.item(delete),
        Some(RowKey::Object(..)) => menu
            .item(act("Open", Box::new(OpenSelected)))
            .item(act("Open structure", Box::new(OpenStructure))),
        Some(RowKey::Note(_)) | None => add(menu),
    }
}

fn edit_reader(
    (sidebar, writer): (&Entity<Sidebar>, ConnectionId),
    menu: PopupMenu,
    cx: &App,
) -> PopupMenu {
    let saved = sidebar.read(cx).saved(cx);
    let reader = saved
        .connection(writer)
        .and_then(|writer| writer.saved.target.saved_reader())
        .filter(|id| saved.connection(*id).is_some());
    let Some(id) = reader else { return menu };
    let sidebar = sidebar.clone();
    menu.item(PopupMenuItem::new("Edit reader").on_click(move |_, _, cx| {
        sidebar.update(cx, |_, cx| {
            cx.emit(super::SidebarEvent::OpenForm(
                crate::connection_form::Subject::Saved(id),
            ));
        });
    }))
}

fn move_menu(
    (sidebar, item): (&Entity<Sidebar>, Item),
    menu: PopupMenu,
    (window, cx): MenuContext<'_, '_>,
) -> PopupMenu {
    let sidebar = sidebar.clone();
    menu.submenu("Move to", window, cx, move |menu, _, cx| {
        let destinations = destinations((&sidebar, item), cx);
        destinations.into_iter().fold(menu, |menu, (folder, name)| {
            let sidebar = sidebar.clone();
            menu.item(PopupMenuItem::new(name).on_click(move |_, _, cx| {
                sidebar.update(cx, |sidebar, cx| sidebar.move_into((item, folder), cx));
            }))
        })
    })
}

/// Every folder the item can move into, and the top level.
fn destinations(
    (sidebar, item): (&Entity<Sidebar>, Item),
    cx: &App,
) -> Vec<(Option<FolderId>, SharedString)> {
    let saved = sidebar.read(cx).saved(cx);
    let folders = saved.folder_paths();
    let top = (None, SharedString::from("Top level"));
    [top]
        .into_iter()
        .chain(
            folders
                .into_iter()
                .map(|(id, path)| (Some(id), path.into())),
        )
        .filter(|(folder, _)| {
            saved.folder_of(item) != Some(*folder) && moved_into(saved, (item, *folder)).is_some()
        })
        .collect()
}
