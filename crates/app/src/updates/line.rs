use datawicket_store::Settings;
use datawicket_ui::{ActiveTokens, CONTROL_HEIGHT, CONTROL_RADIUS, FocusRing, Icon, IconName};
use gpui::{
    Context, InteractiveElement, IntoElement, ParentElement, Render, StatefulInteractiveElement,
    Styled, Task, Window, accesskit::Role, div, px,
};
use gpui_component::tooltip::Tooltip;
use semver::Version;
use time::OffsetDateTime;

use super::{check::UpdateCheck, github::release_page};
use crate::{bridge::Bridge, services::Services};

/// Takes no room while this is the newest version.
pub struct UpdateLine {
    check: UpdateCheck,
    bridge: Bridge,
    newer: Option<Version>,
    checking: Option<Task<()>>,
}

impl UpdateLine {
    /// Checks whenever its window comes to the front. A timer would wake the Mac for nobody.
    pub fn new(services: &Services, window: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.observe_window_activation(window, |line, window, cx| {
            if window.is_window_active() {
                line.check(cx);
            }
        })
        .detach();
        Self {
            check: UpdateCheck {
                settings: Settings::new(services.store.clone()),
                ask_github: services.ask_github.clone(),
            },
            bridge: services.bridge.clone(),
            newer: None,
            checking: None,
        }
    }

    fn check(&mut self, cx: &mut Context<Self>) {
        if self.checking.is_some() {
            return;
        }
        let check = self.check.clone();
        let checking = self
            .bridge
            .run(async move { check.newer_version(OffsetDateTime::now_utc()).await });
        self.checking = Some(cx.spawn(async move |line, cx| {
            // Nobody asked for this, so a failure is not worth an alert.
            let newer = checking.await.ok().and_then(Result::ok);
            line.update(cx, |line, cx| line.finish(newer, cx))
                .unwrap_or(());
        }));
    }

    fn finish(&mut self, checked: Option<Option<Version>>, cx: &mut Context<Self>) {
        self.checking = None;
        if let Some(newer) = checked {
            self.newer = newer;
            cx.notify();
        }
    }
}

impl Render for UpdateLine {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tokens = cx.tokens();
        let line = div().px(px(8.));
        let Some(version) = &self.newer else {
            return line;
        };
        let page = release_page(version);
        let label = format!("Version {version} is out");
        line.pb(px(8.)).child(
            div()
                .id("update")
                .role(Role::Link)
                .aria_label(format!("{label}. Open the download page"))
                .focus_ring(tokens)
                .h(CONTROL_HEIGHT)
                .px(px(8.))
                .flex()
                .items_center()
                .gap(px(8.))
                .rounded(CONTROL_RADIUS)
                .text_color(tokens.dim)
                .hover(|style| style.bg(tokens.hover).text_color(tokens.text))
                .child(Icon::from(IconName::ArrowUpRight))
                .child(div().flex_1().min_w_0().truncate().child(label))
                .tooltip(|window, cx| Tooltip::new("Open the download page").build(window, cx))
                .on_click(move |_, _, cx| cx.open_url(&page)),
        )
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use gpui::{AppContext, Modifiers, TestAppContext};
    use gpui_component::Root;

    use super::*;
    use crate::test_world::{World, wait_until};

    #[gpui::test]
    fn leads_to_the_page_of_the_newer_version(cx: &mut TestAppContext) {
        let world = World::new(&[]);
        let mut services = world.services(cx);
        services.ask_github = Arc::new(|| Box::pin(async { Ok(Version::new(1_000, 0, 0)) }));
        cx.update(|cx| datawicket_ui::init(cx).unwrap());
        let mut line = None;
        let (_, cx) = cx.add_window_view(|window, cx| {
            let view = cx.new(|cx| UpdateLine::new(&services, window, cx));
            line = Some(view.clone());
            Root::new(view, window, cx)
        });
        let line = line.unwrap();
        assert_eq!(line.read_with(cx, |line, _| line.newer.clone()), None);

        cx.update(|window, _| window.activate_window());
        wait_until(cx, |cx| line.read_with(cx, |line, _| line.newer.is_some()));
        cx.run_until_parked();
        cx.simulate_click(gpui::point(px(40.), px(12.)), Modifiers::default());
        assert_eq!(
            cx.opened_url().as_deref(),
            Some("https://github.com/isaacpovey/datawicket/releases/tag/v1000.0.0")
        );
    }
}
