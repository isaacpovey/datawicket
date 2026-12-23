use datawicket_core::APP_NAME;
use gpui::{
    App, AppContext, Context, IntoElement, Render, TaskExt, TitlebarOptions, Window, WindowOptions,
    div,
};

struct EmptyWindow;

impl Render for EmptyWindow {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

fn open_empty_window(cx: &mut App) {
    let options = WindowOptions {
        titlebar: Some(TitlebarOptions {
            title: Some(APP_NAME.into()),
            ..TitlebarOptions::default()
        }),
        ..WindowOptions::default()
    };
    cx.open_window(options, |_, cx| cx.new(|_| EmptyWindow))
        .detach_and_log_err(cx);
    cx.activate(true);
}

fn main() {
    gpui_platform::application().run(open_empty_window);
}
