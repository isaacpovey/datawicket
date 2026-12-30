use std::ops::Range;

use datawicket_access::Effect;
use datawicket_core::{
    connection::{AgentId, ConnectionId},
    operation::Risk,
};
use datawicket_store::Agent;
use datawicket_ui::{ActiveTokens, Button, ConnectionLabel, EffectControl, Icon, IconName, Tokens};
use gpui::{
    AnyElement, App, Context, Div, ElementId, FontWeight, InteractiveElement, IntoElement,
    ParentElement, Pixels, SharedString, Stateful, StatefulInteractiveElement, Styled, Window,
    accesskit::Role, div, prelude::FluentBuilder, px,
};
use gpui_component::tooltip::Tooltip;
use time::OffsetDateTime;

use super::{
    identity::{agent_icon, identity_line},
    known::SavedLevels,
    page::AgentsPage,
    rows::{CELLS, Cell, Row, RowKey},
    words::{counted, has_lapsed, identity_in_short, last_used, name_of},
};
use crate::sidebar::{Fold, FolderRow};

const NAME_WIDTH: Pixels = px(180.);
const SEES_WIDTH: Pixels = px(164.);
const USED_WIDTH: Pixels = px(165.);
const RISK_WIDTH: Pixels = px(176.);
const ROW_PADDING: Pixels = px(14.);
/// Deeper folders look like this one, or no room would be left for the names.
const DEEPEST_INDENT: u16 = 4;
const CHANGED_OUTSIDE: &str = "This access was changed outside DataWicket.";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Table {
    Agents,
    Blocked,
    Levels,
}

fn table_of(row: &Row) -> Option<Table> {
    match row {
        Row::AgentsHead | Row::Agent(_) | Row::ChangedAgent(_) | Row::NoAgents => {
            Some(Table::Agents)
        }
        Row::BlockedHead { .. } | Row::Blocked(_) => Some(Table::Blocked),
        Row::LevelsHead
        | Row::Folder(_)
        | Row::Levels { .. }
        | Row::ChangedLevels(_)
        | Row::NoConnections => Some(Table::Levels),
        Row::Footnote => None,
    }
}

impl AgentsPage {
    pub(super) fn row(
        &self,
        position: usize,
        (window, cx): (&Window, &Context<Self>),
    ) -> AnyElement {
        let Some(row) = self.rows.get(position) else {
            return div().into_any_element();
        };
        let line = match row {
            Row::AgentsHead => agents_head(cx),
            Row::Agent(id) | Row::Blocked(id) => self.agent(*id, cx),
            Row::ChangedAgent(id) => self.changed_agent(*id, cx),
            Row::NoAgents => note(
                "No agent is allowed to use your databases yet. One that you add asks the first \
                 time that it needs one.",
                cx,
            ),
            Row::BlockedHead { agents, fold } => blocked_head((*agents, *fold), cx),
            Row::LevelsHead => return levels_title(cx).into_any_element(),
            Row::Folder(folder) => folder_line(folder, cx),
            Row::Levels { connection, depth } => self.levels((*connection, *depth), (window, cx)),
            Row::ChangedLevels(connection) => self.changed_levels(*connection, cx),
            Row::NoConnections => note("Add a connection to choose what agents can do on it.", cx),
            Row::Footnote => return footnote(cx).into_any_element(),
        };
        let below = self.rows.get(position + 1);
        let is_last = below.and_then(table_of) != table_of(row);
        let is_first = matches!(row, Row::AgentsHead | Row::BlockedHead { .. });
        let line =
            framed((line, is_last), cx).when(is_first, |line| line.border_t_1().rounded_t(px(8.)));
        let has_gap = matches!(row, Row::BlockedHead { .. });
        let line = match row.key() {
            None => line.into_any_element(),
            Some(key) => self
                .with_keyboard((line, key), (window, cx))
                .into_any_element(),
        };
        div()
            .w_full()
            .when(has_gap, |row| row.pt(px(16.)))
            .child(line)
            .into_any_element()
    }

    /// Shows where the keyboard is, and takes it there with a click.
    fn with_keyboard(
        &self,
        (line, key): (Div, RowKey),
        (window, cx): (&Window, &Context<Self>),
    ) -> Stateful<Div> {
        let tokens = cx.tokens();
        let is_selected = self.has_keyboard(key, window);
        let has_ring = is_selected && !matches!(key, RowKey::Levels(_));
        let is_shown = match key {
            RowKey::Agent(agent) => self.shown_agent(cx) == Some(agent),
            RowKey::ChangedAgent(_)
            | RowKey::BlockedHead
            | RowKey::Folder(_)
            | RowKey::Levels(_)
            | RowKey::ChangedLevels(_) => false,
        };
        let line = line
            .id(row_id(key))
            .role(Role::ListBoxOption)
            .aria_selected(is_selected)
            .when(is_shown, |line| line.bg(tokens.selected))
            .when(has_ring, |line| line.border_1().border_color(tokens.accent));
        match key {
            RowKey::Agent(_) | RowKey::BlockedHead | RowKey::Folder(_) => line
                .when(!is_shown, |line| line.hover(|style| style.bg(tokens.hover)))
                .on_click(cx.listener(move |page, _, window, cx| {
                    page.click_row(key, (window, cx));
                })),
            // Only their buttons act.
            RowKey::ChangedAgent(_) | RowKey::Levels(_) | RowKey::ChangedLevels(_) => line,
        }
    }

    fn has_keyboard(&self, key: RowKey, window: &Window) -> bool {
        self.pointer.selected() == Some(&key)
            && self.focus.is_focused(window)
            && window.last_input_was_keyboard()
    }

    fn agent(&self, id: AgentId, cx: &Context<Self>) -> Div {
        let tokens = cx.tokens();
        let agent = self.access(cx).ok().and_then(|access| access.agent(id));
        let Some(agent) = agent else {
            return div();
        };
        let words = identity_in_short((&agent.identity, agent.signer.as_deref()));
        let now = OffsetDateTime::now_utc();
        let line = columns(px(44.)).child(
            cell(NAME_WIDTH)
                .flex()
                .items_center()
                .gap(px(8.))
                .child(agent_icon(&agent.identity))
                .child(
                    with_whole("name", name_of((&agent.identity, &agent.name)))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(tokens.text),
                ),
        );
        let line = line.child(
            div()
                .flex_1()
                .min_w_0()
                .child(identity_line((&agent.identity, words), tokens).truncate()),
        );
        match agent.blocked {
            true => line.child(
                Button::new("Unblock")
                    .in_a_list()
                    .on_click(cx.listener(move |page, _, _, cx| page.forget(id, cx))),
            ),
            false => line
                .text_color(tokens.muted)
                .child(cell(SEES_WIDTH).child(self.sees((agent, now), cx)))
                .child(cell(USED_WIDTH).child(last_used((agent.last_used_at, now)))),
        }
    }

    fn sees(&self, (agent, now): (&Agent, OffsetDateTime), cx: &App) -> String {
        if has_lapsed((agent, now)) {
            return "Nothing, unused for too long".to_owned();
        }
        // Those that were deleted, or that this version cannot open, are not in the panel either.
        let known = self.services.known.read(cx);
        let connections = agent.connections.iter();
        counted(connections.filter(|id| known.find(**id).is_some()).count())
    }

    fn changed_agent(&self, id: AgentId, cx: &Context<Self>) -> Div {
        let words = format!("{CHANGED_OUTSIDE} The agent sees nothing until you let it in again.");
        let button = Button::new("Ask me again")
            .in_a_list()
            .on_click(cx.listener(move |page, _, _, cx| page.forget(id, cx)));
        warning((words, button), cx)
    }

    fn changed_levels(&self, connection: ConnectionId, cx: &Context<Self>) -> Div {
        let words = format!("{CHANGED_OUTSIDE} What is shown here applies until you set it again.");
        let button = Button::new("Set again")
            .in_a_list()
            .on_click(cx.listener(move |page, _, _, cx| page.set_again(connection, cx)));
        warning((words, button), cx)
    }

    fn levels(
        &self,
        (id, depth): (ConnectionId, usize),
        (window, cx): (&Window, &Context<Self>),
    ) -> Div {
        let known = self.services.known.read(cx).find(id);
        let levels = self.access(cx).ok().and_then(|it| it.levels_of(id));
        let label = known.map(|known| ConnectionLabel::new("name", known.face.clone()));
        let line = columns(px(42.)).child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .pl(indent(depth))
                .children(label.map(|label| div().min_w_0().child(label))),
        );
        let at = self
            .has_keyboard(RowKey::Levels(id), window)
            .then(|| CELLS[self.selected_column(cx)]);
        let controls = [Risk::Read, Risk::Change, Risk::High].into_iter();
        match levels {
            None => line,
            Some(levels) => line.children(controls.map(|risk| {
                if risk != Risk::Read && known.is_some_and(|it| it.saved.read_only) {
                    return cell(RISK_WIDTH)
                        .child(datawicket_ui::Pill::new("Deny").icon(IconName::Lock));
                }
                let at = at.filter(|cell| cell.risk == risk).map(|cell| cell.effect);
                cell(RISK_WIDTH).child(control((id, levels, risk), at, cx))
            })),
        }
    }
}

fn control(
    (connection, levels, risk): (ConnectionId, SavedLevels, Risk),
    at: Option<Effect>,
    cx: &Context<AgentsPage>,
) -> EffectControl {
    let choose = cx.listener(move |page, effect: &Effect, window, cx| {
        let cell = Cell {
            risk,
            effect: *effect,
        };
        page.click((connection, cell), (window, cx));
    });
    EffectControl::new(name_of_risk(risk), levels.that_apply().effect(risk))
        .in_a_list(at)
        .on_select(choose)
}

fn name_of_risk(risk: Risk) -> &'static str {
    match risk {
        Risk::Read => "Read",
        Risk::Change => "Change data",
        Risk::High => "High risk",
    }
}

fn row_id(key: RowKey) -> ElementId {
    match key {
        RowKey::Agent(id) | RowKey::ChangedAgent(id) => id.0.into(),
        RowKey::BlockedHead => "blocked".into(),
        RowKey::Folder(id) => id.0.into(),
        RowKey::Levels(id) => id.0.into(),
        RowKey::ChangedLevels(id) => format!("changed {}", id.0).into(),
    }
}

/// Where the levels for one kind of operation are in a table this wide.
pub fn column_place((column, table): (usize, Pixels)) -> Range<Pixels> {
    let risks = CELLS.iter().skip(column).step_by(3).skip(1);
    let after: Pixels = risks.map(|_| RISK_WIDTH).sum();
    let end = table - ROW_PADDING - after;
    end - RISK_WIDTH..end
}

fn columns(height: Pixels) -> Div {
    div().min_h(height).px(ROW_PADDING).flex().items_center()
}

fn cell(width: Pixels) -> Div {
    div().w(width).flex_none().min_w_0().pr(px(12.)).truncate()
}

/// Cut where there is no more room, with all of it on hover.
fn with_whole(id: &'static str, text: SharedString) -> Stateful<Div> {
    let whole = text.clone();
    div()
        .id(id)
        .truncate()
        .child(text)
        .tooltip(move |window, cx| Tooltip::new(whole.clone()).build(window, cx))
}

fn indent(depth: usize) -> Pixels {
    let steps = u16::try_from(depth).map_or(DEEPEST_INDENT, |depth| depth.min(DEEPEST_INDENT));
    px(18.) * f32::from(steps)
}

/// The rows of a table draw its frame together.
fn framed((line, is_last): (Div, bool), cx: &App) -> Div {
    line.w_full()
        .border_x_1()
        .border_b_1()
        .border_color(cx.tokens().line)
        .when(is_last, |line| line.rounded_b(px(8.)))
}

fn head(cx: &App) -> Div {
    columns(px(32.))
        .text_size(px(12.))
        .text_color(cx.tokens().muted)
}

fn agents_head(cx: &App) -> Div {
    head(cx)
        .child(cell(NAME_WIDTH).child("Agent"))
        .child(div().flex_1().child("Identity"))
        .child(cell(SEES_WIDTH).child("Can see"))
        .child(cell(USED_WIDTH).child("Last used"))
}

fn levels_title(cx: &App) -> Div {
    let columns = [Risk::Read, Risk::Change, Risk::High].map(name_of_risk);
    let head = head(cx)
        .child(div().flex_1().child("Connection"))
        .children(columns.map(|name| cell(RISK_WIDTH).child(name)));
    div()
        .w_full()
        .pt(px(28.))
        .child(
            div()
                .text_size(px(15.))
                .font_weight(FontWeight::SEMIBOLD)
                .child("What agents can do"),
        )
        .child(
            div()
                .pt(px(2.))
                .pb(px(12.))
                .text_color(cx.tokens().muted)
                .child(
                    "Applies to every agent that can see the connection. A change here ends the \
                     temporary access to it.",
                ),
        )
        .child(framed((head, false), cx).border_t_1().rounded_t(px(8.)))
}

fn footnote(cx: &App) -> Div {
    div()
        .py(px(12.))
        .text_size(px(12.))
        .line_height(px(18.))
        .text_color(cx.tokens().muted)
        .child(
            "High risk covers schema changes, drops, and updates or deletes with no filter. Agents \
             can never drop a database.",
        )
}

fn chevron(fold: Fold, tokens: &Tokens) -> Div {
    let icon = match fold {
        Fold::Open => IconName::ChevronDown,
        Fold::Collapsed => IconName::ChevronRight,
    };
    div()
        .flex_none()
        .pr(px(6.))
        .text_color(tokens.dim)
        .child(Icon::from(icon).size(px(12.)))
}

fn folder_line(folder: &FolderRow, cx: &App) -> Div {
    let tokens = cx.tokens();
    let count = match folder.fold {
        Fold::Open => None,
        Fold::Collapsed => Some(div().flex_none().child(counted(folder.connections))),
    };
    columns(px(32.))
        .bg(tokens.raised)
        .text_color(tokens.muted)
        .child(div().flex_none().w(indent(folder.depth)))
        .child(chevron(folder.fold, tokens))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(with_whole("name", folder.name.clone())),
        )
        .children(count)
}

fn blocked_head((agents, fold): (usize, Fold), cx: &App) -> Div {
    let tokens = cx.tokens();
    let hint = match fold {
        Fold::Collapsed => None,
        Fold::Open => Some(
            div()
                .flex_1()
                .min_w_0()
                .pl(px(12.))
                .text_size(px(12.))
                .text_color(tokens.dim)
                .child("They have no access. One that you unblock has to ask again."),
        ),
    };
    columns(px(32.))
        .bg(tokens.raised)
        .text_color(tokens.muted)
        .child(chevron(fold, tokens))
        .child(format!("Blocked agents ({agents})"))
        .children(hint)
}

fn note(words: &'static str, cx: &App) -> Div {
    columns(px(44.)).text_color(cx.tokens().muted).child(words)
}

fn warning((words, button): (String, Button), cx: &App) -> Div {
    let tokens = cx.tokens();
    columns(px(44.))
        .py(px(6.))
        .gap(px(10.))
        .text_color(tokens.amber)
        .child(Icon::from(IconName::Shield))
        .child(div().flex_1().min_w_0().child(words))
        .child(button)
}
