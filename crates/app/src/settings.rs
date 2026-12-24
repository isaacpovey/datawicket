//! The page with what can be set, and how it is saved.

use datawicket_store::{Setting, SettingKey, Settings, StoreError};
use datawicket_ui::{ActiveTokens, Appearance, SegmentedControl, title};
use gpui::{
    App, Context, FocusHandle, Focusable, InteractiveElement, IntoElement, ParentElement, Render,
    Styled, Window, div, px,
};

use crate::{error::AppError, services::Services};

const THEME: SettingKey = SettingKey("theme");

pub async fn load_appearance(settings: &Settings) -> Result<Appearance, StoreError> {
    Ok(settings.load(THEME).await?.unwrap_or_default())
}

pub struct SettingsPage {
    services: Services,
    focus: FocusHandle,
}

impl SettingsPage {
    pub fn new(services: Services, cx: &Context<Self>) -> Self {
        Self {
            services,
            focus: cx.focus_handle(),
        }
    }

    fn choose(&self, appearance: Appearance, cx: &mut Context<Self>) {
        appearance.choose(cx);
        let settings = Settings::new(self.services.store.clone());
        let setting = Setting {
            key: THEME,
            value: appearance,
        };
        let work = async move {
            let saved = settings.save(setting).await;
            saved.map_err(AppError::SettingsNotSaved)
        };
        self.services.change(work, cx);
        cx.notify();
    }
}

impl Focusable for SettingsPage {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for SettingsPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tokens = cx.tokens();
        let theme = SegmentedControl::new("theme", Appearance::current(cx))
            .segment(Appearance::System, "System")
            .segment(Appearance::Light, "Light")
            .segment(Appearance::Dark, "Dark")
            .on_select(cx.listener(|page, appearance, _, cx| page.choose(*appearance, cx)));
        div()
            .size_full()
            .track_focus(&self.focus)
            .px(px(28.))
            .py(px(22.))
            .flex()
            .flex_col()
            .gap(px(16.))
            .child(title("Settings"))
            .child(
                div()
                    .max_w(px(640.))
                    .h(px(52.))
                    .px(px(14.))
                    .flex()
                    .items_center()
                    .justify_between()
                    .border_1()
                    .border_color(tokens.line)
                    .rounded(px(9.))
                    .child("Theme")
                    .child(theme),
            )
    }
}
