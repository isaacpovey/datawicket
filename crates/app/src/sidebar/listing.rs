use datawicket_core::{catalog::CatalogObject, connection::ConnectionId, engine::EngineError};
use datawicket_runtime::{ConnectionError, Connections};
use gpui::{Context, Task};
use tokio_util::task::AbortOnDropHandle;

use super::{
    MissingPassword, Sidebar, SidebarEvent,
    link::{Status, Work, person},
    objects::{Contents, objects},
};
use crate::console::sentence;

pub enum Listing {
    Finished(Contents),
    /// The connection is not open. Its state says why.
    NotOpen,
}

impl Sidebar {
    /// After a change to what is in a connection. The rows stay until the answer is here. An answer
    /// that is on its way already can be from before the change, so it is asked for once more after
    /// that one. Asking anew for each change would show nothing while they keep coming.
    pub fn list_again(&mut self, id: ConnectionId, cx: &Context<Self>) {
        let link = self.links.get_mut(&id);
        let Some(link) = link.filter(|link| link.shows_what_is_there()) else {
            return;
        };
        if let Some(work) = &mut link.work {
            work.is_outdated = true;
            return;
        }
        let connections = self.services.connections.clone();
        let listing = self.services.bridge.run(list_again(connections, id));
        link.work = Some(Work::new(follow_listing((id, listing), cx)));
    }

    fn finish_listing(&mut self, (id, listing): (ConnectionId, Listing), cx: &mut Context<Self>) {
        let Some(link) = self.links.get_mut(&id) else {
            return;
        };
        let before = link.contents.take();
        link.contents = match listing {
            Listing::Finished(contents) => Some(contents.instead_of(before)),
            Listing::NotOpen => before.filter(|it| *it != Contents::Loading),
        };
        let work = link.work.take();
        if let Status::NeedsPassword(lacking) = link.status() {
            let opened = id;
            cx.emit(SidebarEvent::AskPassword(MissingPassword {
                opened,
                lacking,
            }));
        }
        self.state_changed(cx);
        if work.is_some_and(|work| work.is_outdated) {
            self.list_again(id, cx);
        }
    }
}

pub fn follow_listing(
    (id, listing): (ConnectionId, AbortOnDropHandle<Listing>),
    cx: &Context<Sidebar>,
) -> Task<()> {
    cx.spawn(async move |sidebar, cx| {
        let listing = listing
            .await
            .unwrap_or_else(|panic| Listing::Finished(failed(&panic)));
        sidebar
            .update(cx, |sidebar, cx| sidebar.finish_listing((id, listing), cx))
            .unwrap_or(());
    })
}

/// Opens the connection if needed.
pub async fn list(connections: Connections, connection: ConnectionId) -> Listing {
    let Ok(session) = connections.open(person(connection)).await else {
        return Listing::NotOpen;
    };
    Listing::Finished(match session.catalog().await {
        Ok(catalog) => Contents::Listed(objects(&catalog)),
        Err(error) => failed(&error),
    })
}

/// Never opens the connection, because nobody asked for that.
async fn list_again(connections: Connections, connection: ConnectionId) -> Listing {
    match catalog_if_open(connections, connection).await {
        Ok(Some(catalog)) => Listing::Finished(Contents::Listed(objects(&catalog))),
        Ok(None) | Err(ConnectionError::Engine(EngineError::Lost)) => Listing::NotOpen,
        Err(error) => Listing::Finished(failed(&error)),
    }
}

async fn catalog_if_open(
    connections: Connections,
    connection: ConnectionId,
) -> Result<Option<Vec<CatalogObject>>, ConnectionError> {
    let Some(session) = connections.already_open(person(connection)).await? else {
        return Ok(None);
    };
    Ok(Some(session.catalog().await?))
}

fn failed(error: &impl ToString) -> Contents {
    Contents::Failed(sentence(&error.to_string()).into())
}

#[cfg(test)]
mod tests {
    use datawicket_core::connection::Environment;
    use gpui::TestAppContext;

    use super::*;
    use crate::test_world::World;

    #[gpui::test]
    fn listing_again_does_not_open_a_closed_connection(cx: &mut TestAppContext) {
        let world = World::new(&[Environment::Development]);
        let connections = world.services(cx).connections;
        let shop = world.connections[0].id;
        world.block_on(connections.open(person(shop))).unwrap();
        // It starts once somebody waits for it.
        let listing = list_again(connections.clone(), shop);
        connections.close(person(shop));
        assert!(matches!(world.block_on(listing), Listing::NotOpen));
        assert_eq!(*world.database.connects.lock().unwrap(), 1);
    }
}
