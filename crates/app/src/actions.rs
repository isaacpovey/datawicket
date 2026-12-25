use datawicket_core::APP_NAME;
use datawicket_ui::{Button, shortcut_text};
use gpui::{
    Action, App, FocusHandle, KeyBinding, Menu, MenuItem, OsAction, SharedString, SystemMenuType,
    Window, actions,
};
use gpui_component::input::{Copy, Cut, Paste, Redo, SelectAll, Undo};

use crate::{
    about, agents, approvals, complete, connection_form, data, grid, main_window, playground,
    search_list,
    sidebar::{self, Direction},
    structure, tree,
};

actions!(
    datawicket,
    [
        SearchOrJump,
        RunStatement,
        RunAll,
        CancelRun,
        NewQuery,
        NewConnection,
        NewFolder,
        GoToConnections,
        CloseTab,
        Save,
        Find,
        ToggleSidebar,
        ToggleDetails,
        EditCell,
        OpenRow,
        ShowDetails,
        CancelEdit,
        CopyCells,
        CopyCellsAs,
        CopyAsSql,
        OpenStructure,
        Refresh,
        ShowAgents,
        ShowApprovals,
        ShowHistory,
        ShowSavedQueries,
        ShowSettings,
        CloseWindow,
        Minimize,
        Zoom,
        Hide,
        HideOthers,
        ShowAll,
        Quit,
        ShowAbout,
    ]
);

/// Opens the tab at this position, counted from zero.
#[derive(Debug, Clone, PartialEq, Action)]
#[action(namespace = datawicket, no_json)]
pub struct GoToTab(pub usize);

/// The key context a grid sets, so that plain keys only act on cells.
const GRID: Option<&str> = Some("Grid");

const EDITOR: Option<&str> = Some("Console > Input");

pub fn init(cx: &mut App) {
    cx.bind_keys(shortcuts());
    cx.set_menus(menus());
    cx.on_action(|_: &Hide, cx| cx.hide());
    cx.on_action(|_: &HideOthers, cx| cx.hide_other_apps());
    cx.on_action(|_: &ShowAll, cx| cx.unhide_other_apps());
    cx.on_action(|_: &Quit, cx| main_window::quit(cx));
    cx.on_action(|_: &ShowAbout, cx| about::open(cx));
}

fn shortcuts() -> Vec<KeyBinding> {
    let in_a_grid = [
        KeyBinding::new("enter", EditCell, GRID),
        KeyBinding::new("space", OpenRow, GRID),
        KeyBinding::new("escape", CancelEdit, GRID),
        KeyBinding::new("cmd-c", CopyCells, GRID),
        KeyBinding::new("alt-cmd-c", CopyCellsAs, GRID),
    ];
    // The editor has other uses for these keys.
    let in_an_editor = [
        KeyBinding::new("cmd-enter", RunStatement, EDITOR),
        KeyBinding::new("shift-cmd-enter", RunAll, EDITOR),
        KeyBinding::new("cmd-.", CancelRun, EDITOR),
    ];
    everywhere()
        .into_iter()
        .chain(in_a_grid)
        .chain(in_an_editor)
        .chain(tab_shortcuts())
        .chain(agents::shortcuts())
        .chain(approvals::shortcuts())
        .chain(grid::shortcuts())
        .chain(complete::shortcuts())
        .chain(tree::shortcuts())
        .chain(playground::shortcuts())
        .chain(sidebar::shortcuts())
        .chain(connection_form::shortcuts())
        .chain(search_list::shortcuts())
        .chain(structure::shortcuts())
        .chain(data::shortcuts())
        .collect()
}

fn tab_shortcuts() -> impl Iterator<Item = KeyBinding> {
    [
        "cmd-1", "cmd-2", "cmd-3", "cmd-4", "cmd-5", "cmd-6", "cmd-7", "cmd-8", "cmd-9",
    ]
    .into_iter()
    .zip(0..)
    .map(|(keys, position)| KeyBinding::new(keys, GoToTab(position), None))
}

fn everywhere() -> Vec<KeyBinding> {
    vec![
        KeyBinding::new("cmd-k", SearchOrJump, None),
        KeyBinding::new("cmd-enter", RunStatement, None),
        KeyBinding::new("shift-cmd-enter", RunAll, None),
        KeyBinding::new("cmd-.", CancelRun, None),
        KeyBinding::new("cmd-t", NewQuery, None),
        KeyBinding::new("cmd-n", NewConnection, None),
        KeyBinding::new("shift-cmd-n", NewFolder, None),
        KeyBinding::new("cmd-0", GoToConnections, None),
        KeyBinding::new("cmd-w", CloseTab, None),
        KeyBinding::new("cmd-s", Save, None),
        KeyBinding::new("cmd-f", Find, None),
        KeyBinding::new("cmd-r", Refresh, None),
        KeyBinding::new("cmd-b", ToggleSidebar, None),
        KeyBinding::new("alt-cmd-b", ToggleDetails, None),
        KeyBinding::new("shift-cmd-a", ShowApprovals, None),
        KeyBinding::new("cmd-,", ShowSettings, None),
        KeyBinding::new("shift-cmd-w", CloseWindow, None),
        KeyBinding::new("cmd-m", Minimize, None),
        KeyBinding::new("cmd-h", Hide, None),
        KeyBinding::new("alt-cmd-h", HideOthers, None),
        KeyBinding::new("cmd-q", Quit, None),
    ]
}

/// macOS greys out an item while nothing on screen handles its action.
fn menus() -> Vec<Menu> {
    vec![
        app_menu(),
        Menu::new("File").items([
            MenuItem::action("New Query", NewQuery),
            MenuItem::action("New Connection", NewConnection),
            MenuItem::action("New Folder", NewFolder),
            MenuItem::separator(),
            MenuItem::action("Save", Save),
            MenuItem::separator(),
            MenuItem::action("Close Tab", CloseTab),
            MenuItem::action("Close Window", CloseWindow),
        ]),
        Menu::new("Edit").items([
            MenuItem::os_action("Undo", Undo, OsAction::Undo),
            MenuItem::os_action("Redo", Redo, OsAction::Redo),
            MenuItem::separator(),
            MenuItem::os_action("Cut", Cut, OsAction::Cut),
            MenuItem::os_action("Copy", Copy, OsAction::Copy),
            MenuItem::os_action("Paste", Paste, OsAction::Paste),
            MenuItem::os_action("Select All", SelectAll, OsAction::SelectAll),
            MenuItem::separator(),
            MenuItem::action("Copy Cells", CopyCells),
            MenuItem::action("Copy Cells As…", CopyCellsAs),
            MenuItem::separator(),
            MenuItem::action("Find", Find),
        ]),
        Menu::new("View").items([
            MenuItem::action("Search or Jump To…", SearchOrJump),
            MenuItem::action("Connections", GoToConnections),
            MenuItem::action("Approvals", ShowApprovals),
            MenuItem::action("Agents", ShowAgents),
            MenuItem::action("History", ShowHistory),
            MenuItem::action("Saved Queries", ShowSavedQueries),
            MenuItem::separator(),
            MenuItem::action("Refresh", Refresh),
            MenuItem::separator(),
            MenuItem::action("Show or Hide Sidebar", ToggleSidebar),
            MenuItem::action("Show or Hide Details", ToggleDetails),
        ]),
        Menu::new("Query").items([
            MenuItem::action("Run Statement", RunStatement),
            MenuItem::action("Run All", RunAll),
            MenuItem::action("Cancel", CancelRun),
        ]),
        Menu::new("Window").items([
            MenuItem::action("Minimize", Minimize),
            MenuItem::action("Zoom", Zoom),
        ]),
    ]
}

fn app_menu() -> Menu {
    Menu::new(APP_NAME).items([
        MenuItem::action(format!("About {APP_NAME}"), ShowAbout),
        MenuItem::separator(),
        MenuItem::action("Settings…", ShowSettings),
        MenuItem::separator(),
        MenuItem::os_submenu("Services", SystemMenuType::Services),
        MenuItem::separator(),
        MenuItem::action(format!("Hide {APP_NAME}"), Hide),
        MenuItem::action("Hide Others", HideOthers),
        MenuItem::action("Show All", ShowAll),
        MenuItem::separator(),
        MenuItem::action(format!("Quit {APP_NAME}"), Quit),
    ])
}

/// What the menu bar leaves out, because it acts on a selection that has a menu of its own.
pub fn on_what_is_selected() -> Vec<(SharedString, Box<dyn Action>)> {
    let named = |name: &'static str, action: Box<dyn Action>| (name.into(), action);
    vec![
        named("Open Row", Box::new(OpenRow)),
        named("Open Structure", Box::new(OpenStructure)),
        named("Copy as SQL", Box::new(CopyAsSql)),
        named("Select All Rows", Box::new(grid::SelectEverything)),
        named("Edit", Box::new(EditCell)),
        named("Edit as Text", Box::new(data::EditAsText)),
        named("Set to Null", Box::new(data::SetNull)),
        named("Add a Row", Box::new(data::AddRow)),
        named("Copy as a New Row", Box::new(data::CopyRow)),
        named("Delete Rows", Box::new(data::DeleteRows)),
        named("Filter by This Value", Box::new(data::FilterByValue)),
        named("Leave Out This Value", Box::new(data::LeaveOutValue)),
        named("Open Linked Row", Box::new(data::OpenLinkedRow)),
        named("Edit Connection", Box::new(sidebar::EditConnection)),
        named("Duplicate Connection", Box::new(sidebar::Duplicate)),
        named("Move Up", Box::new(sidebar::MoveOnePlace(Direction::Up))),
        named(
            "Move Down",
            Box::new(sidebar::MoveOnePlace(Direction::Down)),
        ),
        named("Rename", Box::new(sidebar::Rename)),
        named("Delete", Box::new(sidebar::Delete)),
        named("Rename Query", Box::new(search_list::Rename)),
        named("Delete Query", Box::new(search_list::Delete)),
    ]
}

/// The keys bound to an action, to show next to its name.
pub fn shortcut_of(action: &dyn Action, window: &Window) -> Option<String> {
    let binding = window.highest_precedence_binding_for_action(action)?;
    keys_of(&binding)
}

/// The same action can have other keys in other places. These work where this handle is.
pub fn shortcut_in(keyboard: &FocusHandle, action: &dyn Action, window: &Window) -> Option<String> {
    keys_of(&window.highest_precedence_binding_for_action_in(action, keyboard)?)
}

fn keys_of(binding: &KeyBinding) -> Option<String> {
    let [keystroke] = binding.keystrokes() else {
        return None;
    };
    Some(shortcut_text(keystroke.inner()))
}

/// A button that runs an action and shows its shortcut.
pub fn button_for(action: impl Action, button: Button, window: &Window) -> Button {
    with_shortcut(button, &action, window)
        .on_click(move |_, window, cx| window.dispatch_action(action.boxed_clone(), cx))
}

/// The button of a view, which does the same itself wherever the keyboard is.
pub fn with_shortcut(button: Button, action: &dyn Action, window: &Window) -> Button {
    match shortcut_of(action, window) {
        Some(shortcut) => button.shortcut(shortcut),
        None => button,
    }
}
