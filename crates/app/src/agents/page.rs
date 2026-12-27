use std::{collections::BTreeSet, ops::Range, time::Duration};

use datawicket_core::{
    connection::{AgentId, ConnectionId, FolderId},
    operation::Risk,
};
use datawicket_runtime::AgentAccess;
use datawicket_store::StoreError;
use gpui::{
    App, AppContext, Context, Entity, FocusHandle, Focusable, ListAlignment, ListState, Pixels,
    ScrollHandle, Subscription, Task, Window, px,
};
use time::OffsetDateTime;

use super::{
    asking::Asking,
    change_access,
    known::{AgentStore, NewLevel, SavedAccess},
    panel::AgentPanel,
    pointer::Pointer,
    question::{ask_first, ask_unless_set},
    row_view::column_place,
    rows::{CELLS, Cell, Choice, Listing, Row, RowKey, choice, difference},
};
use crate::{
    search_list::Step,
    services::{LastChange, Services},
    sidebar::Fold,
};

/// Times are shown in words that are this old at most.
const LOOKS_AGAIN_AFTER: Duration = Duration::from_secs(30);

/// Who may use the databases, and what agents can do there.
pub struct AgentsPage {
    pub(super) services: Services,
    pub(super) rows: Vec<Row>,
    pub(super) list: ListState,
    /// Of the table, where it is wider than the page.
    pub(super) sideways: ScrollHandle,
    pub(super) pointer: Pointer<RowKey>,
    /// Which of [`CELLS`] the keyboard is at, in every row that has them.
    column: usize,
    collapsed: BTreeSet<FolderId>,
    blocked: Fold,
    pub(super) panel: Entity<AgentPanel>,
    pub(super) focus: FocusHandle,
    _changes: [Subscription; 3],
    _time: Task<()>,
}

impl AgentsPage {
    pub fn new(services: Services, cx: &mut Context<Self>) -> Self {
        let services = Services {
            // Taking access away must not wait for a change elsewhere, such as one that waits for
            // the Keychain.
            last_change: LastChange::default(),
            ..services
        };
        let panel = cx.new(|cx| AgentPanel::new(services.clone(), cx));
        let changes = [
            cx.observe(&services.agents, |page: &mut Self, _, cx| page.refresh(cx)),
            cx.observe(&services.known, |page, _, cx| page.refresh(cx)),
            cx.observe(&services.asking, |_, _, cx| cx.notify()),
        ];
        let mut page = Self {
            _time: cx.spawn(async move |page, cx| {
                // An error means that the page is gone.
                while let Ok(until) = page.update(cx, Self::look_again) {
                    cx.background_executor().timer(until).await;
                }
            }),
            services,
            rows: Vec::new(),
            list: ListState::new(0, ListAlignment::Top, px(200.)),
            sideways: ScrollHandle::new(),
            pointer: Pointer::new(Vec::new()),
            column: 0,
            collapsed: BTreeSet::new(),
            blocked: Fold::Collapsed,
            panel,
            focus: cx.focus_handle().tab_stop(true),
            _changes: changes,
        };
        page.refresh(cx);
        page.pointer = Pointer::new(page.pointer.rows().to_vec());
        if let Some(RowKey::Agent(first)) = page.pointer.selected() {
            page.show_agent(*first, cx);
        }
        page
    }

    pub fn panel(&self) -> Entity<AgentPanel> {
        self.panel.clone()
    }

    /// What they do now, for the bottom of the window.
    pub fn keys(&self, (window, cx): (&Window, &App)) -> &'static str {
        match self.panel.read(cx).is_ticking((window, cx)) {
            true => "↑↓ move   Space show or hide",
            false => "↑↓ move   ←→ choose a level   ↵ select",
        }
    }

    pub(super) fn access<'a>(&self, cx: &'a App) -> Result<&'a SavedAccess, &'a StoreError> {
        self.services.agents.read(cx).read()
    }

    /// Lists what is saved now. The keyboard and the scrolling stay where they were.
    fn refresh(&mut self, cx: &mut Context<Self>) {
        let rows = match self.access(cx) {
            Err(_) => Vec::new(),
            Ok(access) => Listing {
                access,
                saved: &self.services.known.read(cx).tree,
                collapsed: &self.collapsed,
                blocked: self.blocked,
            }
            .rows(),
        };
        let (changed, count) = difference(&self.rows, &rows);
        self.list.splice(changed, count);
        self.pointer
            .list(rows.iter().filter_map(Row::key).collect());
        self.rows = rows;
        cx.notify();
    }

    /// Returns when to do so again.
    fn look_again(&mut self, cx: &mut Context<Self>) -> Duration {
        cx.notify();
        self.panel.update(cx, |_, cx| cx.notify());
        let now = OffsetDateTime::now_utc();
        let access = self.access(cx).ok().into_iter();
        let grants = access.flat_map(|access| access.grants_last(now));
        // One that ends now would otherwise be looked at again at once, over and over.
        let grants = grants.filter(|left| !left.is_zero());
        grants.fold(LOOKS_AGAIN_AFTER, Duration::min)
    }

    pub(super) fn pause(&self, access: AgentAccess, cx: &App) {
        let change = |store: AgentStore| async move { store.set_access(access).await };
        change_access(change, (&self.services, cx));
    }

    pub(super) fn answer_waiting(&self, cx: &mut Context<Self>) {
        self.services.asking.update(cx, Asking::show_again);
    }

    pub(super) fn step(&mut self, step: Step, cx: &mut Context<Self>) {
        self.pointer.step(step);
        self.reveal_selected(cx);
        cx.notify();
    }

    fn last_column(&self, cx: &App) -> usize {
        if let Some(RowKey::Levels(id)) = self.pointer.selected()
            && self
                .services
                .known
                .read(cx)
                .find(*id)
                .is_some_and(|it| it.saved.read_only)
        {
            CELLS.partition_point(|cell| cell.risk == Risk::Read) - 1
        } else {
            CELLS.len() - 1
        }
    }

    pub(super) fn selected_column(&self, cx: &App) -> usize {
        self.column.min(self.last_column(cx))
    }

    fn reveal_selected(&self, cx: &App) {
        let selected = self.pointer.selected().copied();
        let position = self.rows.iter().position(|row| row.key() == selected);
        if let (Some(_), Some(position)) = (selected, position) {
            self.list.scroll_to_reveal_item(position);
        }
        if let Some(RowKey::Levels(_)) = selected {
            self.reveal_column(cx);
        }
    }

    fn reveal_column(&self, cx: &App) {
        let table = &self.sideways;
        let width = table.bounds().size.width;
        let mut offset = table.offset();
        let shown = column_place((self.selected_column(cx), width + table.max_offset().x));
        offset.x = revealed(offset.x, (shown, width));
        table.set_offset(offset);
    }

    pub(super) fn step_aside(&mut self, step: Step, cx: &mut Context<Self>) {
        let fold = match step {
            Step::Previous => Fold::Collapsed,
            Step::Next => Fold::Open,
        };
        match self.pointer.selected().copied() {
            Some(RowKey::Levels(_)) => {
                self.column = match step {
                    Step::Previous => self.selected_column(cx).saturating_sub(1),
                    Step::Next => (self.column + 1).min(self.last_column(cx)),
                };
                self.reveal_column(cx);
                cx.notify();
            }
            Some(RowKey::Folder(folder)) => self.fold_folder((folder, fold), cx),
            Some(RowKey::BlockedHead) => self.fold_blocked(fold, cx),
            Some(RowKey::Agent(_) | RowKey::ChangedAgent(_) | RowKey::ChangedLevels(_)) | None => {}
        }
    }

    pub(super) fn act(&mut self, (window, cx): (&mut Window, &mut Context<Self>)) {
        match self.pointer.selected().copied() {
            Some(RowKey::Agent(agent)) => self.show_agent(agent, cx),
            Some(RowKey::ChangedAgent(agent)) => self.forget(agent, cx),
            Some(RowKey::BlockedHead) => self.fold_blocked(self.blocked.other(), cx),
            Some(RowKey::Folder(folder)) => {
                self.fold_folder((folder, self.fold_of(folder).other()), cx);
            }
            Some(RowKey::Levels(connection)) => {
                if let Some(cell) = CELLS.get(self.selected_column(cx)) {
                    self.choose((connection, *cell), (window, cx));
                }
            }
            Some(RowKey::ChangedLevels(connection)) => self.set_again(connection, cx),
            None => {}
        }
    }

    /// What was clicked has the keyboard from then on.
    /// Returns `false` when the row is gone.
    fn go_to(&mut self, row: RowKey, (window, cx): (&mut Window, &mut Context<Self>)) -> bool {
        self.focus.focus(window, cx);
        cx.notify();
        self.pointer.point_at(&row)
    }

    pub(super) fn click_row(
        &mut self,
        row: RowKey,
        (window, cx): (&mut Window, &mut Context<Self>),
    ) {
        if self.go_to(row, (window, cx)) {
            self.act((window, cx));
        }
    }

    pub(super) fn show_agent(&self, agent: AgentId, cx: &mut Context<Self>) {
        self.panel.update(cx, |panel, cx| panel.show(agent, cx));
        cx.notify();
    }

    pub(super) fn shown_agent(&self, cx: &App) -> Option<AgentId> {
        self.panel.read(cx).agent()
    }

    fn fold_of(&self, folder: FolderId) -> Fold {
        match self.collapsed.contains(&folder) {
            true => Fold::Collapsed,
            false => Fold::Open,
        }
    }

    fn fold_folder(&mut self, (folder, fold): (FolderId, Fold), cx: &mut Context<Self>) {
        match fold {
            Fold::Open => self.collapsed.remove(&folder),
            Fold::Collapsed => self.collapsed.insert(folder),
        };
        self.refresh(cx);
    }

    fn fold_blocked(&mut self, fold: Fold, cx: &mut Context<Self>) {
        self.blocked = fold;
        self.refresh(cx);
    }

    pub(super) fn forget(&self, agent: AgentId, cx: &App) {
        let change = move |store: AgentStore| async move { store.forget(agent).await };
        change_access(change, (&self.services, cx));
    }

    pub(super) fn set_again(&self, connection: ConnectionId, cx: &App) {
        let change = move |store: AgentStore| async move { store.set_again(connection).await };
        change_access(change, (&self.services, cx));
    }

    pub(super) fn click(
        &mut self,
        (connection, cell): (ConnectionId, Cell),
        (window, cx): (&mut Window, &mut Context<Self>),
    ) {
        if self.go_to(RowKey::Levels(connection), (window, cx)) {
            self.column = CELLS.iter().position(|it| *it == cell).unwrap_or(0);
            self.choose((connection, cell), (window, cx));
        }
    }

    fn choose(
        &self,
        (connection, cell): (ConnectionId, Cell),
        (window, cx): (&mut Window, &mut Context<Self>),
    ) {
        let levels = self.access(cx).ok().and_then(|it| it.levels_of(connection));
        let known = self.services.known.read(cx).find(connection);
        let (Some(levels), Some(known)) = (levels, known) else {
            return;
        };
        if known.saved.read_only && cell.risk != Risk::Read {
            return;
        }
        let new = NewLevel {
            connection,
            environment: known.environment,
            risk: cell.risk,
            effect: cell.effect,
        };
        let question = (new, known.face.name.clone(), self.services.clone());
        match choice((levels, known.environment), cell) {
            Choice::Save => save_level(new, (&self.services, cx)),
            Choice::AskUnlessSet => ask_unless_set(question, (window, cx)),
            Choice::AskFirst => ask_first(question, (window, cx)),
        }
    }
}

/// Moves the table no further than it takes to show all of this part.
fn revealed(offset: Pixels, (part, width): (Range<Pixels>, Pixels)) -> Pixels {
    offset.min(width - part.end).max(-part.start)
}

pub(super) fn save_level(new: NewLevel, (services, cx): (&Services, &App)) {
    let change = move |store: AgentStore| async move { store.set_level(new).await };
    change_access(change, (services, cx));
}

impl Focusable for AgentsPage {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_column_comes_into_view_and_the_table_moves_no_further() {
        // Of a table that is 720 wide.
        let last = column_place((8, px(720.)));
        assert_eq!(last, px(530.)..px(706.));
        for (offset, column, expected) in [(0., 8, -206.), (-206., 5, -206.), (-206., 0, -178.)] {
            let part = column_place((column, px(720.)));
            assert_eq!(revealed(px(offset), (part, px(500.))), px(expected));
        }
        assert_eq!(revealed(px(0.), (last, px(900.))), px(0.));
    }
}
