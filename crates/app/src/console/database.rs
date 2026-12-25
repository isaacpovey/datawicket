use std::ops::Not;

use datawicket_core::{
    catalog::{CatalogObject, ObjectKind},
    engine::DatabaseChoice,
};
use datawicket_runtime::{ConnectionError, ConnectionState, Connections, SessionKey};
use datawicket_ui::PickerChip;
use gpui::{
    App, Context, IntoElement, ParentElement, SharedString, Styled, Task, WeakEntity, Window, div,
    px,
};
use gpui_component::menu::{DropdownMenu, PopupMenu, PopupMenuItem};

use super::{
    Console, ContentChanged,
    problem::{Problem, sentence},
    runner::session_key,
};
use crate::grid::one_line;

/// What the picker offers.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Offer {
    Loading,
    Names(Vec<String>),
    Failed(SharedString),
}

impl Console {
    /// Only for engines where a run can start in any database.
    pub(super) fn database_picker(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let database = self.database(cx)?;
        let label = div().max_w(px(200.)).truncate().child(one_line(&database));
        let console = cx.weak_entity();
        Some(
            PickerChip::new("Database", label).dropdown_menu(move |menu, window, cx| {
                let known = console.read_with(cx, |console, _| {
                    Some(console.link.as_ref()?.databases.clone())
                });
                let known = known.ok().flatten().unwrap_or_default();
                let offer = known.is_empty().not().then_some(Offer::Names(known));
                let offer = offer.unwrap_or(Offer::Loading);
                refresh((&console, offer.clone()), (window, cx));
                with_offer(menu, (&offer, &console))
            }),
        )
    }

    /// Where the next run starts out.
    pub(super) fn database(&self, cx: &App) -> Option<String> {
        self.name_of(self.link.as_ref()?.database.as_ref(), cx)
    }

    /// Where the results came from, once that is not what the picker says.
    pub(super) fn earlier_database(&self, cx: &App) -> Option<String> {
        let shown = self.shown.as_ref()?;
        let database = self.name_of(shown.database.as_ref(), cx);
        database.filter(|earlier| self.database(cx).as_ref() != Some(earlier))
    }

    /// After every change to [`Self::database`].
    pub(super) fn suggest_in_database(&self, cx: &mut Context<Self>) {
        let database = self.database(cx).unwrap_or_default();
        self.completion
            .update(cx, |completion, cx| completion.set_database(database, cx));
    }

    fn name_of(&self, chosen: Option<&String>, cx: &App) -> Option<String> {
        match self.connection(cx)?.engine.descriptor().databases {
            DatabaseChoice::OnePerConnection => None,
            DatabaseChoice::OnePerRun { default } => {
                let own = self.link.as_ref()?.connection.target.database.as_ref();
                Some(chosen.or(own).map_or(default, String::as_str).to_owned())
            }
        }
    }

    /// Ends a run, which was meant for the database before. An export is of results that say
    /// where they came from.
    pub(super) fn choose_database(&mut self, name: String, cx: &mut Context<Self>) {
        let is_other = self.database(cx).is_some_and(|before| before != name);
        if is_other && self.work.as_ref().is_some_and(|work| !work.is_export()) {
            self.end_work(cx);
            self.refresh_names(cx);
            self.problem = Some(Problem::database_changed());
        }
        if is_other {
            self.unstarted = None;
        }
        if let Some(link) = &mut self.link {
            link.database = Some(name);
            self.suggest_in_database(cx);
            cx.emit(ContentChanged);
            cx.notify();
        }
    }
}

/// Reads the names again each time the menu opens, because a script can make a database.
fn refresh(
    (console, shown): (&WeakEntity<Console>, Offer),
    (window, cx): (&mut Window, &mut Context<PopupMenu>),
) {
    let console = console.clone();
    let names = console.read_with(cx, |console, _| {
        let key = session_key(&console.link.as_ref()?.connection);
        let connections = console.services.connections.clone();
        Some((key, console.services.bridge.run(names(connections, key))))
    });
    let Some((key, names)) = names.ok().flatten() else {
        return;
    };
    cx.spawn_in(window, async move |menu, cx| {
        // It fails only if the work panicked, and then the menu stays as it is.
        let Ok(names) = names.await else {
            return;
        };
        if let Ok(names) = &names {
            // The tab was closed.
            console
                .update(cx, |console, _| console.remember_databases(key, names))
                .unwrap_or(());
        }
        let offer = match names {
            Ok(names) => Offer::Names(names),
            Err(error) => Offer::Failed(sentence(&error.to_string()).into()),
        };
        if offer == shown {
            return;
        }
        let build =
            |menu, _: &mut Window, _: &mut Context<PopupMenu>| with_offer(menu, (&offer, &console));
        // The menu was closed.
        menu.update_in(cx, |menu, window, cx| menu.rebuild(window, cx, build))
            .unwrap_or(());
    })
    .detach();
}

impl Console {
    /// The one that a tab was opened with can be gone by now, and then the default is better.
    pub(super) fn look_for_database(
        &self,
        (key, name): (SessionKey, String),
        cx: &Context<Self>,
    ) -> Task<()> {
        let connections = self.services.connections.clone();
        let names = self.services.bridge.run(names_once_open(connections, key));
        cx.spawn(async move |console, cx| {
            // Without an answer the tab stays where it is, and a run says what is wrong.
            let Ok(Ok(Some(names))) = names.await else {
                return;
            };
            if names.contains(&name) {
                return;
            }
            // The tab was closed.
            console
                .update(cx, |console, cx| console.leave_database(&name, cx))
                .unwrap_or(());
        })
    }

    /// Not once something was sent there, because that may have made it.
    fn leave_database(&mut self, name: &str, cx: &mut Context<Self>) {
        if self.work.is_some() || self.shown.is_some() {
            return;
        }
        if let Some(link) = &mut self.link
            && link.database.take_if(|chosen| chosen == name).is_some()
        {
            self.suggest_in_database(cx);
            cx.emit(ContentChanged);
            cx.notify();
        }
    }

    fn remember_databases(&mut self, key: SessionKey, names: &[String]) {
        if let Some(link) = &mut self.link
            && session_key(&link.connection) == key
        {
            link.databases = names.to_vec();
        }
    }
}

async fn names(connections: Connections, key: SessionKey) -> Result<Vec<String>, ConnectionError> {
    let catalog = connections.open(key).await?.catalog().await;
    Ok(databases(&catalog.map_err(ConnectionError::from)?))
}

/// Never opens the connection, because looking at a script should not make anybody sign in. `None`
/// when it was closed again at once.
async fn names_once_open(
    connections: Connections,
    key: SessionKey,
) -> Result<Option<Vec<String>>, ConnectionError> {
    let mut state = connections.state(key);
    let is_open = |state: &ConnectionState| matches!(state, ConnectionState::Open);
    // Fails only when the app quits, and then no session is open either.
    state.wait_for(is_open).await.map(drop).unwrap_or(());
    let Some(session) = connections.already_open(key).await? else {
        return Ok(None);
    };
    let catalog = session.catalog().await.map_err(ConnectionError::from)?;
    Ok(Some(databases(&catalog)))
}

fn databases(catalog: &[CatalogObject]) -> Vec<String> {
    let databases = catalog
        .iter()
        .filter(|it| it.object.kind == ObjectKind::Database);
    databases
        .filter_map(|it| it.object.path.last().cloned())
        .collect()
}

fn with_offer(menu: PopupMenu, (offer, console): (&Offer, &WeakEntity<Console>)) -> PopupMenu {
    let words = |words: SharedString| PopupMenuItem::new(words).disabled(true);
    match offer {
        Offer::Loading => menu.item(words("Loading…".into())),
        Offer::Failed(reason) => menu.item(words(reason.clone())),
        Offer::Names(names) if names.is_empty() => menu.item(words("No databases yet".into())),
        Offer::Names(names) => names
            .iter()
            .map(|name| item(name.clone(), console.clone()))
            .fold(menu.scrollable(true).max_h(px(400.)), PopupMenu::item),
    }
}

fn item(name: String, console: WeakEntity<Console>) -> PopupMenuItem {
    PopupMenuItem::new(one_line(&name)).on_click(move |_, _, cx| {
        // The tab was closed.
        console
            .update(cx, |console, cx| console.choose_database(name.clone(), cx))
            .unwrap_or(());
    })
}
