//! Which part of the app answers a click on a notification. GPUI keeps one handler for all of them.

use std::rc::Rc;

use gpui::{App, Global, SystemNotificationResponse};

type Handler = Rc<dyn Fn(&SystemNotificationResponse, &mut App)>;

#[derive(Default)]
struct Handlers(Vec<Handler>);

impl Global for Handlers {}

/// `handler` gets every click, also those on the notifications of others.
pub fn on_click(handler: impl Fn(&SystemNotificationResponse, &mut App) + 'static, cx: &mut App) {
    if !cx.has_global::<Handlers>() {
        cx.set_global(Handlers::default());
        cx.on_system_notification_response(|response, cx| {
            for handler in cx.global::<Handlers>().0.clone() {
                handler(&response, cx);
            }
        });
    }
    cx.global_mut::<Handlers>().0.push(Rc::new(handler));
}
