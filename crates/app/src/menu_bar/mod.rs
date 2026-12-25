//! The icon that stays while no window is open, its menu, and what is said about running on.

mod items;
mod login_item;
mod notice;
mod once;

use std::sync::Arc;

use datawicket_core::APP_NAME;
use datawicket_runtime::AgentAccess;
use gpui::{App, AppContext, Context, Entity, Global, Subscription};
use tokio::sync::mpsc;
use tray_icon::{
    Icon, TrayIcon, TrayIconBuilder,
    menu::{IsMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem},
};

use self::items::{Item, items};
#[cfg(test)]
pub use self::once::KEEPS_RUNNING;
pub use self::once::say_that_it_keeps_running;
use crate::{
    agents,
    alert::{self, Afterwards},
    approvals,
    error::AppError,
    main_window,
    services::Services,
    shell::Page,
};

const GLYPH: &[u8] = include_bytes!("../../../../docs/plan/icon/glyph.svg");
/// Turns the 24 px drawing into 36 px once GPUI has doubled it: 18 points on a Retina screen.
const GLYPH_SCALE: f32 = 0.75;

const OPEN: &str = "open";
const APPROVALS: &str = "approvals";
const PAUSE: &str = "pause";
const RESUME: &str = "resume";
const QUIT: &str = "quit";

/// The icon goes away when this is dropped.
struct MenuBar {
    services: Services,
    icon: TrayIcon,
    items: Vec<Item>,
    login: LoginItem,
    _changes: [Subscription; 2],
}

/// Whether to offer that the app opens at login.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LoginItem {
    /// Until the first agent is let in.
    NotYet,
    /// Before now, or it is not needed.
    Settled,
}

struct Shown {
    _menu_bar: Entity<MenuBar>,
}

impl Global for Shown {}

pub fn show(services: Services, cx: &mut App) -> Result<(), AppError> {
    let items = current(&services, cx);
    let icon = TrayIconBuilder::new()
        .with_menu(Box::new(menu(&items)?))
        .with_icon_templated(glyph(cx)?)
        .with_tooltip(APP_NAME)
        .build()?;
    act_on_clicks(services.clone(), cx);
    let menu_bar = cx.new(|cx: &mut Context<MenuBar>| MenuBar {
        _changes: [
            cx.observe(&services.waiting, |menu_bar: &mut MenuBar, _, cx| {
                menu_bar.refresh(cx)
            }),
            cx.observe(&services.agents, |menu_bar: &mut MenuBar, _, cx| {
                menu_bar.refresh(cx);
                menu_bar.offer_login_item(cx);
            }),
        ],
        services,
        icon,
        items,
        login: LoginItem::NotYet,
    });
    cx.set_global(Shown {
        _menu_bar: menu_bar,
    });
    Ok(())
}

fn current(services: &Services, cx: &App) -> Vec<Item> {
    let access = services.agents.read(cx).read().ok();
    let access = access.map(|saved| saved.access);
    items((&approvals::tagged(services, cx), access))
}

impl MenuBar {
    fn refresh(&mut self, cx: &mut Context<Self>) {
        let items = current(&self.services, cx);
        if items == self.items {
            return;
        }
        match menu(&items) {
            Ok(menu) => self.icon.set_menu(Some(Box::new(menu))),
            Err(error) => return alert::show(error, Afterwards::KeepRunning, cx),
        }
        self.items = items;
        let waiting = self.services.waiting.read(cx).questions().len();
        self.icon
            .set_title((waiting > 0).then(|| waiting.to_string()));
    }

    fn offer_login_item(&mut self, cx: &mut Context<Self>) {
        let access = self.services.agents.read(cx).read().ok();
        let has_agent = access.is_some_and(|access| access.let_in().next().is_some());
        if self.login == LoginItem::Settled || !has_agent {
            return;
        }
        self.login = LoginItem::Settled;
        if !login_item::is_registered() {
            once::offer_to_open_at_login(&self.services, cx);
        }
    }
}

fn menu(items: &[Item]) -> Result<Menu, AppError> {
    let menu = Menu::new();
    for item in items {
        menu.append(item_for(item).as_ref())?;
    }
    Ok(menu)
}

fn item_for(item: &Item) -> Box<dyn IsMenuItem> {
    let action = |(id, label): (&str, &str)| {
        // One "&" would mark a key and not show.
        let label = label.replace('&', "&&");
        Box::new(MenuItem::with_id(id, label, true, None))
    };
    match item {
        Item::Approval { id, label } => action((id, label)),
        Item::MoreApprovals(more) => action((APPROVALS, &format!("and {more} more"))),
        Item::Words(words) => Box::new(MenuItem::new(words, false, None)),
        Item::Separator => Box::new(PredefinedMenuItem::separator()),
        Item::Open => action((OPEN, &format!("Open {APP_NAME}"))),
        Item::Pause => action((PAUSE, "Pause agents")),
        Item::Resume => action((RESUME, "Resume agents")),
        Item::Quit => action((QUIT, &format!("Quit {APP_NAME}"))),
    }
}

/// macOS tints a template image itself and reads only its alpha channel.
fn glyph(cx: &App) -> Result<Icon, AppError> {
    let image = cx
        .svg_renderer()
        .render_single_frame(GLYPH, GLYPH_SCALE)
        .map_err(|error| AppError::menu_bar_glyph(&error))?;
    let size = image.size(0);
    let pixels = image.as_bytes(0).unwrap_or_default().to_vec();
    Icon::from_rgba(pixels, size.width.into(), size.height.into())
        .map_err(|error| AppError::menu_bar_glyph(&error))
}

fn act_on_clicks(services: Services, cx: &App) {
    let (clicks, mut clicked) = mpsc::unbounded_channel();
    MenuEvent::set_event_handler(Some(Arc::new(move |event: MenuEvent| {
        // Fails only once the app is quitting.
        clicks.send(event).ok();
    })));
    cx.spawn(async move |cx| {
        while let Some(event) = clicked.recv().await {
            cx.update(|cx| match event.id.as_ref() {
                OPEN => main_window::open(cx),
                APPROVALS => main_window::open_page(Page::Approvals, cx),
                PAUSE => agents::set_access(AgentAccess::Paused, (&services, cx)),
                RESUME => agents::set_access(AgentAccess::On, (&services, cx)),
                QUIT => main_window::quit(cx),
                approval => approvals::open_tagged(approval, cx),
            });
        }
    })
    .detach();
}
