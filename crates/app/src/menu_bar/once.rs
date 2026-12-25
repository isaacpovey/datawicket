//! What is said or offered a single time, however often its reason comes up again.

use datawicket_core::APP_NAME;
use datawicket_store::{Setting, SettingKey, Settings, StoreError};
use gpui::App;

use super::{login_item, notice::Notice};
use crate::{
    alert::{self, Afterwards},
    error::AppError,
    main_window,
    services::Services,
};

pub const KEEPS_RUNNING: SettingKey = SettingKey("said_that_it_keeps_running");
const LOGIN_ITEM: SettingKey = SettingKey("offered_to_open_at_login");

/// For when the last window closes.
pub fn say_that_it_keeps_running(services: &Services, cx: &App) {
    let notice = Notice {
        title: format!("{APP_NAME} is still running"),
        message: format!("{APP_NAME} keeps running so agents can reach your databases."),
        fine: "OK",
        instead: ("Quit instead", main_window::quit),
    };
    show_once((KEEPS_RUNNING, notice), (services, cx));
}

/// Agents can only ask while the app runs.
pub fn offer_to_open_at_login(services: &Services, cx: &App) {
    let notice = Notice {
        title: format!("Open {APP_NAME} when you log in?"),
        message: format!(
            "Agents can only reach your databases while {APP_NAME} runs. It starts without a \
             window. You can change this in System Settings."
        ),
        fine: "Not now",
        instead: ("Open at login", |cx| {
            if let Err(error) = login_item::register() {
                alert::show(error, Afterwards::KeepRunning, cx);
            }
        }),
    };
    show_once((LOGIN_ITEM, notice), (services, cx));
}

/// Remembers it first. Asking a second time would be worse than not being read once.
fn show_once((key, notice): (SettingKey, Notice), (services, cx): (&Services, &App)) {
    let services = services.clone();
    cx.spawn(async move |cx| {
        // Two can be due at the same moment, and they open in the same place.
        let turn = services.notices.clone().lock_owned().await;
        let settings = Settings::new(services.store.clone());
        let remembering = services.saved.track(is_first_time((settings, key)));
        let remembering = services.bridge.run(remembering);
        let first = remembering.await.map_err(AppError::BackgroundWork);
        match first.and_then(|it| it.map_err(AppError::NotRemembered)) {
            Ok(Time::First) => notice.show(turn, cx).await,
            Ok(Time::Later) => {}
            Err(error) => cx.update(|cx| alert::show(error, Afterwards::KeepRunning, cx)),
        }
    })
    .detach();
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Time {
    First,
    Later,
}

async fn is_first_time((settings, key): (Settings, SettingKey)) -> Result<Time, StoreError> {
    if settings.load(key).await?.unwrap_or(false) {
        return Ok(Time::Later);
    }
    settings.save(Setting { key, value: true }).await?;
    Ok(Time::First)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use gpui::{AnyWindowHandle, AppContext, TestAppContext};

    use super::*;
    use crate::test_world::World;

    #[test]
    fn each_thing_is_said_once() {
        let world = World::new(&[]);
        let settings = Settings::new(world.store.clone());
        let time = |key| {
            world
                .block_on(is_first_time((settings.clone(), key)))
                .unwrap()
        };
        assert_eq!(time(KEEPS_RUNNING), Time::First);
        assert_eq!(time(KEEPS_RUNNING), Time::Later);
        assert_eq!(time(LOGIN_ITEM), Time::First);
    }
    #[gpui::test]
    fn two_notices_come_one_after_the_other(cx: &mut TestAppContext) {
        cx.update(|cx| datawicket_ui::init(cx).unwrap());
        let world = World::new(&[]);
        let services = world.services(cx);
        cx.update(|cx| {
            offer_to_open_at_login(&services, cx);
            say_that_it_keeps_running(&services, cx);
        });
        for _ in 0..2 {
            let notice = wait_for_a_window(cx);
            cx.update_window(notice, |_, window, _| window.remove_window())
                .unwrap();
        }
    }

    #[track_caller]
    fn wait_for_a_window(cx: &mut TestAppContext) -> AnyWindowHandle {
        for _ in 0..1_000 {
            cx.run_until_parked();
            match cx.windows()[..] {
                [] => std::thread::sleep(Duration::from_millis(5)),
                [notice] => return notice,
                [..] => panic!("one covers the other"),
            }
        }
        panic!("it never opened")
    }
}
