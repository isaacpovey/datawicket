use std::collections::HashMap;

use datawicket_access::TemporaryGrant;
use datawicket_core::{
    agent::AgentIdentity,
    connection::{AgentId, ConnectionId},
};
use datawicket_store::{Agent, Checked, GrantId};
use datawicket_ui::{
    ActiveTokens, Button, ButtonKind, ConnectionLabel, EmptyState, KeyValueList, code_text,
};
use gpui::{
    AnyElement, App, AppContext, Context, Div, Entity, Focusable, FontWeight, InteractiveElement,
    IntoElement, ParentElement, Render, StatefulInteractiveElement, Styled, Subscription, Window,
    div, prelude::FluentBuilder, px,
};
use time::OffsetDateTime;

use super::{
    change_access, change_access_or,
    identity::{agent_tile, identity_line},
    known::{AgentStore, GrantScope, SavedAccess, Sight},
    local_time::{clock, date, local},
    ticks::{Place, Tick, Ticks},
    visible::visible_path,
    words::{
        chose_its_name, has_lapsed, identity_in_short, lasts_for, name_of, reach_of, signed_as,
        temporarily_allowed,
    },
};
use crate::services::Services;

/// Rows before the list of connections scrolls.
const MOST_ROWS: usize = 10;

/// Everything about one agent, beside the page.
pub struct AgentPanel {
    services: Services,
    agent: Option<AgentId>,
    ticks: Entity<Ticks>,
    /// What the person chose last, until that is saved.
    chosen: HashMap<(AgentId, ConnectionId), Sight>,
    _changes: [Subscription; 3],
}

impl AgentPanel {
    pub fn new(services: Services, cx: &mut Context<Self>) -> Self {
        let ticks = cx.new(|cx| Ticks::new((&services.known, Place::Panel), cx));
        Self {
            _changes: [
                cx.observe(&services.agents, |panel, _, cx| {
                    if panel.services.last_change.is_made() {
                        panel.chosen.clear();
                    }
                    panel.refresh(cx);
                }),
                cx.observe(&services.known, |_, _, cx| cx.notify()),
                cx.subscribe(&ticks, |panel, _, tick, cx| panel.tick(*tick, cx)),
            ],
            services,
            agent: None,
            ticks,
            chosen: HashMap::new(),
        }
    }

    pub fn show(&mut self, agent: AgentId, cx: &mut Context<Self>) {
        self.agent = Some(agent);
        self.refresh(cx);
    }

    /// Whether the keyboard is in the list of connections.
    pub fn is_ticking(&self, (window, cx): (&Window, &App)) -> bool {
        self.ticks.focus_handle(cx).is_focused(window)
    }

    pub fn agent(&self) -> Option<AgentId> {
        self.agent
    }

    /// Shows nobody once the agent is gone.
    fn refresh(&mut self, cx: &mut Context<Self>) {
        if let Ok(access) = self.services.agents.read(cx).read() {
            let agent = self.agent.and_then(|id| access.agent(id));
            self.agent = agent.map(|agent| agent.id);
            let ticked = agent.map(|agent| agent.connections.clone());
            self.ticks
                .update(cx, |ticks, cx| ticks.show(ticked.unwrap_or_default(), cx));
        }
        cx.notify();
    }

    fn tick(&mut self, Tick(id): Tick, cx: &Context<Self>) {
        let known = self.services.known.read(cx).find(id);
        let (Some(agent), Some(known)) = (self.agent, known) else {
            return;
        };
        let connection = known.saved.clone();
        let shown = self.ticks.read(cx).sight_of(id);
        let chosen = self.chosen.entry((agent, id)).or_insert(shown);
        *chosen = chosen.other();
        let sight = *chosen;
        let change = move |store: AgentStore| async move {
            store.set_sight((agent, connection, sight)).await
        };
        let panel = cx.weak_entity();
        let when_failed = move |cx: &mut App| {
            let forgotten = panel.update(cx, |panel, _| panel.chosen.clear());
            // The page may be closed.
            forgotten.unwrap_or(());
        };
        change_access_or((change, when_failed), (&self.services, cx));
    }

    fn stop(&self, grant: GrantId, cx: &Context<Self>) {
        let change = move |store: AgentStore| async move { store.end_grant(grant).await };
        change_access(change, (&self.services, cx));
    }

    fn forget(&self, agent: AgentId, cx: &Context<Self>) {
        let change = move |store: AgentStore| async move { store.forget(agent).await };
        change_access(change, (&self.services, cx));
    }

    fn who(agent: &Agent, cx: &Context<Self>) -> Div {
        let tokens = cx.tokens();
        let identity = &agent.identity;
        let words = identity_in_short((identity, agent.signer.as_deref()));
        div()
            .px(px(20.))
            .py(px(20.))
            .flex()
            .items_center()
            .gap(px(12.))
            .child(agent_tile(identity, tokens))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .font_weight(FontWeight::MEDIUM)
                            .child(name_of((identity, &agent.name))),
                    )
                    .child(identity_line((identity, words), tokens)),
            )
    }

    fn connections(&self, cx: &Context<Self>) -> Div {
        let height = self.ticks.read(cx).height(MOST_ROWS);
        section("Connections it can see", cx).child(
            // As far to the left as the words above.
            div().h(height).mx(px(-13.)).child(self.ticks.clone()),
        )
    }

    /// Only what still counts.
    fn temporary(
        &self,
        (agent, access): (&Agent, &SavedAccess),
        cx: &Context<Self>,
    ) -> Option<Div> {
        let now = OffsetDateTime::now_utc();
        let rows = access.grants.iter().filter_map(|grant| match grant {
            Checked::Trusted(grant) if grant.agent == agent.id && now < grant.until => {
                let scope = self
                    .services
                    .known
                    .read(cx)
                    .find(grant.connection)
                    .and_then(|known| access.grant_scope(&known.saved));
                Some(self.grant_row((id_of(grant), words_for((grant, scope))), cx))
            }
            Checked::Tampered(id) if id.agent == agent.id => {
                let words = "Was changed outside DataWicket, so it does not count".to_owned();
                Some(self.grant_row((*id, words), cx))
            }
            Checked::Trusted(_) | Checked::Tampered(_) => None,
        });
        let rows: Vec<_> = rows.collect();
        (!rows.is_empty()).then(|| section("Temporary access", cx).children(rows))
    }

    fn grant_row(&self, (id, words): (GrantId, String), cx: &Context<Self>) -> AnyElement {
        let known = self.services.known.read(cx).find(id.connection);
        let connection = match known {
            Some(known) => ConnectionLabel::new("name", known.face.clone()).into_any_element(),
            None => "A connection that cannot be opened".into_any_element(),
        };
        div()
            .id(id.connection.0)
            .py(px(4.))
            .flex()
            .items_center()
            .gap(px(12.))
            .child(
                div().flex_1().min_w_0().child(words).child(
                    div()
                        .flex()
                        .text_size(px(12.))
                        .text_color(cx.tokens().muted)
                        .child(connection),
                ),
            )
            .child(
                Button::new("Stop").on_click(cx.listener(move |panel, _, _, cx| {
                    panel.stop(id, cx);
                })),
            )
            .into_any_element()
    }

    fn facts(&self, agent: &Agent) -> KeyValueList {
        let facts = KeyValueList::default();
        let facts = match agent.blocked {
            true => facts,
            false => facts.row("Allowed", date(local(agent.created_at))).row(
                "Lapses",
                format!("After {} unused", lasts_for(&agent.identity)),
            ),
        };
        let home = &self.services.home;
        match &agent.identity {
            AgentIdentity::Verified { team, identifier } => facts.row(
                "Signed as",
                code_text(signed_as((identifier, team))).min_w_0(),
            ),
            AgentIdentity::Unverified { path, script, .. } => {
                let facts = facts.row("Program", code_text(visible_path(path, home)).min_w_0());
                match script {
                    None => facts,
                    Some(script) => {
                        let path = visible_path(&script.path, home);
                        facts.row("Script", code_text(path).min_w_0())
                    }
                }
            }
        }
    }

    fn about(&self, (agent, access): (&Agent, &SavedAccess), cx: &Context<Self>) -> AnyElement {
        let id = agent.id;
        let tokens = cx.tokens();
        let small = |text: &'static str| {
            div()
                .text_size(px(12.))
                .line_height(px(18.))
                .text_color(tokens.muted)
                .child(text)
        };
        let end = match agent.blocked {
            true => Button::new("Unblock"),
            false => Button::new("Remove agent").kind(ButtonKind::Danger),
        };
        let has_lapsed = !agent.blocked && has_lapsed((agent, OffsetDateTime::now_utc()));
        div()
            .id("agent")
            .size_full()
            .overflow_y_scroll()
            .child(Self::who(agent, cx))
            .when(has_lapsed, |panel| {
                panel.child(section("Has to ask again", cx).child(small(
                    "It was not used for too long. It sees nothing until you let it in again.",
                )))
            })
            .when(agent.blocked, |panel| {
                panel.child(section("Blocked", cx).child(small(
                    "It has no access. After you unblock it, start it again, and DataWicket \
                     asks you whether to let it in. It does not ask soon after a block.",
                )))
            })
            .when(!agent.blocked, |panel| {
                panel
                    .child(self.connections(cx))
                    .children(self.temporary((agent, access), cx))
            })
            .child(
                section("Details", cx)
                    .child(div().mx(px(-16.)).child(self.facts(agent)))
                    .when(chose_its_name(&agent.identity), |details| {
                        details.child(small("Any program can use this name."))
                    })
                    .when(!agent.blocked, |details| {
                        details.child(small(reach_of(&agent.identity)))
                    })
                    .child(div().flex().pt(px(8.)).child(
                        end.on_click(cx.listener(move |panel, _, _, cx| panel.forget(id, cx))),
                    )),
            )
            .into_any_element()
    }
}

fn id_of(grant: &TemporaryGrant) -> GrantId {
    GrantId {
        agent: grant.agent,
        connection: grant.connection,
    }
}

fn words_for((grant, scope): (&TemporaryGrant, Option<GrantScope>)) -> String {
    let until = clock(local(grant.until));
    match scope {
        Some(scope) => temporarily_allowed(((grant.up_to, scope), &until)),
        None => format!("Until {until}"),
    }
}

fn section(title: &'static str, cx: &Context<AgentPanel>) -> Div {
    div()
        .px(px(20.))
        .py(px(16.))
        .flex()
        .flex_col()
        .gap(px(6.))
        .border_t_1()
        .border_color(cx.tokens().line)
        .child(div().font_weight(FontWeight::MEDIUM).child(title))
}

impl Render for AgentPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let access = self.services.agents.read(cx).read().ok();
        let shown = access.and_then(|access| Some((access.agent(self.agent?)?, access)));
        match shown {
            Some(shown) => self.about(shown, cx),
            None => EmptyState::title_only("No agent selected").into_any_element(),
        }
    }
}
