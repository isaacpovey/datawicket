use datawicket_runtime::AgentAccess;
use datawicket_ui::{
    ActiveTokens, Button, ButtonKind, CONTROL_RADIUS, ErrorState, Icon, IconName, title,
};
use gpui::{
    AnyElement, Context, Div, InteractiveElement, IntoElement, ParentElement, Render,
    StatefulInteractiveElement, Styled, Window, accesskit::Role, div, list, px,
};

use super::{
    Act, GoLeft, GoRight, LIST_CONTEXT, SelectNext, SelectPrevious, guide,
    page::AgentsPage,
    words::{cannot_connect, name_of},
};
use crate::{console::sentence, search_list::Step};

const PAUSING_ENDS: &str = "Pausing stops what agents are running and ends all temporary access, \
                            which does not come back afterwards.";

impl AgentsPage {
    fn header(&self, cx: &Context<Self>) -> Div {
        let pause = Button::new("Pause all agents")
            .on_click(cx.listener(|page, _, _, cx| page.pause(AgentAccess::Paused, cx)));
        let pause = match self.access(cx).map(|access| access.access) {
            Ok(AgentAccess::Paused) => None,
            // Whatever is saved, agents can be stopped.
            Ok(AgentAccess::On) | Err(_) => Some(pause),
        };
        let connect = Button::new("Connect an agent")
            .icon(IconName::Plus)
            .kind(ButtonKind::Primary)
            .debug_selector(|| "Connect an agent".to_owned())
            .on_click(cx.listener(|page, _, window, cx| {
                guide::show(&page.services.guide, (window, cx));
            }));
        div()
            .flex()
            // Where the page is narrow.
            .flex_wrap()
            .items_center()
            .gap(px(8.))
            .child(title("Agents").flex_1())
            .children(pause)
            .child(connect)
    }

    fn bars(&self, cx: &Context<Self>) -> impl Iterator<Item = Div> + use<> {
        [
            self.unreachable_bar(cx),
            self.paused_bar(cx),
            self.waiting_bar(cx),
        ]
        .into_iter()
        .flatten()
    }

    fn unreachable_bar(&self, cx: &Context<Self>) -> Option<Div> {
        let error = self.services.reachable.as_ref().err()?;
        let bar = bar((cannot_connect(error), None), cx);
        Some(bar.debug_selector(|| "cannot connect".to_owned()))
    }

    fn paused_bar(&self, cx: &Context<Self>) -> Option<Div> {
        match self.access(cx).ok()?.access {
            AgentAccess::On => None,
            AgentAccess::Paused => {
                let words = "All agents are paused. Nothing they ask for runs, and all temporary \
                             access has ended. It does not come back when you resume.";
                let resume = Button::new("Resume")
                    .on_click(cx.listener(|page, _, _, cx| page.pause(AgentAccess::On, cx)));
                Some(bar((words.into(), Some(resume)), cx))
            }
        }
    }

    /// The question itself is above the page, unless it was put aside.
    fn waiting_bar(&self, cx: &Context<Self>) -> Option<Div> {
        let caller = &self.services.asking.read(cx).waiting()?.caller;
        let name = name_of((&caller.identity, &caller.name));
        let answer =
            Button::new("Answer").on_click(cx.listener(|page, _, _, cx| page.answer_waiting(cx)));
        let words = format!("{name} is waiting to use your databases.");
        Some(bar((words, Some(answer)), cx))
    }

    fn content(&self, cx: &Context<Self>) -> AnyElement {
        if let Err(error) = self.access(cx) {
            let agents = self.services.agents.clone();
            let again = Button::new("Try again").on_click(move |_, _, cx| {
                agents.update(cx, |agents, cx| agents.read_again(cx));
            });
            let reason = sentence(&error.to_string());
            return ErrorState::new("What agents may do could not be read", reason)
                .action(again)
                .into_any_element();
        }
        let rows =
            cx.processor(|page, position: usize, window, cx| page.row(position, (&*window, &*cx)));
        let rows = div()
            .id("agents")
            .role(Role::ListBox)
            .aria_label("Agents and what they can do")
            .size_full()
            // Narrower, the names of connections would have no room.
            .min_w(px(720.))
            .track_focus(&self.focus)
            .key_context(LIST_CONTEXT)
            .on_action(cx.listener(|page, _: &SelectPrevious, _, cx| {
                page.step(Step::Previous, cx);
            }))
            .on_action(cx.listener(|page, _: &SelectNext, _, cx| page.step(Step::Next, cx)))
            .on_action(cx.listener(|page, _: &GoLeft, _, cx| {
                page.step_aside(Step::Previous, cx);
            }))
            .on_action(cx.listener(|page, _: &GoRight, _, cx| page.step_aside(Step::Next, cx)))
            .on_action(cx.listener(|page, _: &Act, window, cx| page.act((window, cx))))
            .child(list(self.list.clone(), rows).size_full());
        div()
            .id("agents, sideways")
            .size_full()
            .overflow_x_scroll()
            .track_scroll(&self.sideways)
            .child(rows)
            .into_any_element()
    }
}

fn bar((words, button): (String, Option<Button>), cx: &Context<AgentsPage>) -> Div {
    let tokens = cx.tokens();
    div()
        .px(px(14.))
        .py(px(8.))
        .flex()
        .items_center()
        .gap(px(10.))
        .rounded(CONTROL_RADIUS)
        .bg(tokens.amber_background)
        .text_color(tokens.amber)
        .child(Icon::from(IconName::Agent))
        .child(div().flex_1().min_w_0().child(words))
        .children(button)
}

impl Render for AgentsPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let pausing = match self.access(cx).map(|access| access.access) {
            Ok(AgentAccess::Paused) => None,
            Ok(AgentAccess::On) | Err(_) => Some(
                div()
                    .text_size(px(12.))
                    .line_height(px(18.))
                    .text_color(cx.tokens().dim)
                    .child(PAUSING_ENDS),
            ),
        };
        div()
            .size_full()
            .px(px(28.))
            .pt(px(22.))
            .flex()
            .flex_col()
            .gap(px(16.))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(self.header(cx))
                    .children(pausing),
            )
            .children(self.bars(cx))
            .child(div().flex_1().min_h_0().child(self.content(cx)))
    }
}
