use std::sync::Arc;

use datawicket_core::connection::{Connection, ConnectionId, SignIn};
use datawicket_runtime::ConnectionError;
use datawicket_secrets::{SavedPassword, Secrets, SecretsError};
use datawicket_store::{Connections, Item, MoveItem, StoreError};
use secrecy::SecretString;
use tokio::sync::Mutex;
use tokio_util::task::{TaskTracker, task_tracker::TrackedFuture};

use crate::error::AppError;

/// A position past the end of a folder.
pub const LAST: i64 = i64::MAX;

/// Changes to what is saved, each password together with its connection.
#[derive(Clone)]
pub struct SavedConnections {
    pub store: Connections,
    pub secrets: Arc<dyn Secrets>,
    /// Two changes at once could leave the password of one with the host of the other.
    changing: Arc<Mutex<()>>,
    unfinished: TaskTracker,
}

pub struct NewConnection {
    pub connection: Connection,
    pub password: Option<SecretString>,
}

/// A password that was saved or typed for one of them may be sent to the other.
pub fn has_same_destination(one: &Connection, other: &Connection) -> bool {
    let destination = |it: &Connection| {
        let target = it.target.clone();
        (
            it.engine.clone(),
            target.hosts,
            target.discover_hosts,
            target.user,
        )
    };
    destination(one) == destination(other)
}

fn keeps_password(before: &Connection, now: &Connection) -> bool {
    let uses_one = |it: &Connection| matches!(it.sign_in, SignIn::Password);
    uses_one(before) && uses_one(now) && has_same_destination(before, now)
}

impl SavedConnections {
    pub fn new(store: Connections, secrets: Arc<dyn Secrets>) -> Self {
        Self {
            store,
            secrets,
            changing: Arc::default(),
            unfinished: TaskTracker::new(),
        }
    }

    /// Quitting waits for this change, which may have saved a password but no settings yet.
    pub fn track<W: Future>(&self, change: W) -> TrackedFuture<W> {
        self.unfinished.track_future(change)
    }

    /// Waits for every change that has started.
    pub async fn finish(&self) {
        self.unfinished.close();
        self.unfinished.wait().await;
    }

    /// The saved password, unless it was saved for another destination than this one.
    pub async fn password_for(
        &self,
        connection: &Connection,
    ) -> Result<Option<SecretString>, ConnectionError> {
        let _changing = self.changing.lock().await;
        let saved = self.store.load(connection.id).await?;
        match keeps_password(&saved, connection) {
            true => Ok(self.secrets.get(connection.id).await?),
            false => Ok(None),
        }
    }

    /// The password goes first: a password without a connection could not be found again.
    pub async fn delete(self, id: ConnectionId) -> Result<(), AppError> {
        let _changing = self.changing.lock().await;
        self.secrets.delete(id).await?;
        self.store
            .delete(id)
            .await
            .map_err(AppError::ConnectionsNotChanged)
    }

    pub async fn duplicate(self, id: ConnectionId) -> Result<(), AppError> {
        let _changing = self.changing.lock().await;
        let original = self.load(id).await?;
        let password = self.secrets.get(id).await?;
        let copy = Connection {
            id: ConnectionId::generate(),
            name: format!("{} copy", original.name),
            position: original.position + 1,
            ..original
        };
        self.add(NewConnection {
            connection: copy,
            password,
        })
        .await
    }

    pub async fn create(self, new: NewConnection) -> Result<(), AppError> {
        let _changing = self.changing.lock().await;
        self.add(new).await
    }

    pub async fn rename(self, id: ConnectionId, name: String) -> Result<(), AppError> {
        let _changing = self.changing.lock().await;
        let connection = self.load(id).await?;
        self.store
            .update(Connection { name, ..connection })
            .await
            .map_err(AppError::ConnectionsNotChanged)
    }

    /// Saves all of it or nothing. Without a password, keeps the one that is saved, if it is for
    /// the same destination.
    pub async fn update(self, new: NewConnection) -> Result<(), AppError> {
        let NewConnection {
            connection,
            password,
        } = new;
        let id = connection.id;
        let _changing = self.changing.lock().await;
        let before = self.load(id).await?;
        if password.is_none() && keeps_password(&before, &connection) {
            return self
                .change_row(&before, connection)
                .await
                .map_err(AppError::ConnectionsNotChanged);
        }
        let old_password = self.secrets.get(id).await?;
        self.set_password(id, password).await?;
        if let Err(error) = self.change_row(&before, connection).await {
            self.set_password(id, old_password).await?;
            return Err(AppError::ConnectionsNotChanged(error));
        }
        Ok(())
    }

    async fn load(&self, id: ConnectionId) -> Result<Connection, AppError> {
        self.store
            .load(id)
            .await
            .map_err(AppError::ConnectionsNotChanged)
    }

    /// Saves all of it or nothing.
    async fn add(&self, new: NewConnection) -> Result<(), AppError> {
        let id = new.connection.id;
        self.set_password(id, new.password).await?;
        if let Err(error) = self.store.create(new.connection).await {
            self.secrets.delete(id).await?;
            return Err(AppError::ConnectionsNotChanged(error));
        }
        Ok(())
    }

    /// The settings go last: once they are saved, nothing can fail any more.
    async fn change_row(&self, before: &Connection, now: Connection) -> Result<(), StoreError> {
        if before.folder != now.folder {
            let to = MoveItem {
                item: Item::Connection(now.id),
                folder: now.folder,
                position: LAST,
            };
            self.store.move_to(to).await?;
        }
        self.store.update(now).await
    }

    async fn set_password(
        &self,
        connection: ConnectionId,
        password: Option<SecretString>,
    ) -> Result<(), SecretsError> {
        match password {
            Some(password) => {
                let saved = SavedPassword {
                    connection,
                    password,
                };
                self.secrets.set(saved).await
            }
            None => self.secrets.delete(connection).await,
        }
    }
}

#[cfg(test)]
mod tests {
    use datawicket_core::connection::{Environment, FolderId, HostPort, Target};
    use secrecy::ExposeSecret;

    use super::*;
    use crate::test_world::{World, connection, slow_secrets::SlowSecrets};

    fn on(host: &str) -> Connection {
        let shop = connection(Environment::Production);
        Connection {
            sign_in: SignIn::Password,
            target: Target {
                hosts: vec![HostPort {
                    host: host.to_owned(),
                    port: 5432,
                }],
                ..shop.target
            },
            ..shop
        }
    }

    fn with_password(connection: Connection, password: &str) -> NewConnection {
        NewConnection {
            connection,
            password: Some(password.into()),
        }
    }

    /// Its host and its password.
    async fn found(saved: &SavedConnections, id: ConnectionId) -> (String, Option<String>) {
        let connection = saved.store.load(id).await.unwrap();
        let password = saved.secrets.get(id).await.unwrap();
        (
            connection.target.hosts[0].host.clone(),
            password.map(|it| it.expose_secret().to_owned()),
        )
    }

    #[test]
    fn a_connection_that_is_gone_leaves_no_password_behind() {
        let world = World::new(&[]);
        let saved = world.saved();
        let shop = on("localhost");
        let id = shop.id;
        world.block_on(async {
            let updated = saved.clone().update(with_password(shop, "hunter2")).await;
            assert!(matches!(
                updated,
                Err(AppError::ConnectionsNotChanged(StoreError::NotFound))
            ));
            assert!(saved.secrets.get(id).await.unwrap().is_none());
        });
    }

    #[test]
    fn a_failed_change_keeps_the_old_settings_with_the_old_password() {
        let world = World::new(&[]);
        let saved = world.saved();
        let shop = on("localhost");
        let changed = Connection {
            folder: Some(FolderId::generate()),
            ..on("db.example.com")
        };
        let changed = Connection {
            id: shop.id,
            ..changed
        };
        let id = shop.id;
        world.block_on(async {
            let created = saved.clone().create(with_password(shop, "hunter2")).await;
            created.unwrap();
            let updated = saved.clone().update(with_password(changed, "sesame")).await;
            assert!(updated.is_err());
            let expected = ("localhost".to_owned(), Some("hunter2".to_owned()));
            assert_eq!(found(&saved, id).await, expected);
        });
    }

    #[test]
    fn a_saved_password_is_only_used_where_it_was_saved_for() {
        let world = World::new(&[]);
        let saved = world.saved();
        let shop = on("localhost");
        let id = shop.id;
        let renamed = Connection {
            name: "orders".to_owned(),
            ..shop.clone()
        };
        let elsewhere = Connection {
            id,
            ..on("db.example.com")
        };
        world.block_on(async {
            let created = saved.clone().create(with_password(shop.clone(), "hunter2"));
            created.await.unwrap();
            assert!(saved.password_for(&renamed).await.unwrap().is_some());
            assert!(saved.password_for(&elsewhere).await.unwrap().is_none());

            let without_password = |connection| NewConnection {
                connection,
                password: None,
            };
            let update = |connection| saved.clone().update(without_password(connection));
            update(renamed).await.unwrap();
            assert!(saved.secrets.get(id).await.unwrap().is_some());
            update(elsewhere).await.unwrap();
            assert!(saved.secrets.get(id).await.unwrap().is_none());
        });
    }

    #[test]
    fn another_host_port_user_or_engine_is_another_destination() {
        type Change = fn(&mut Connection);
        let shop = on("localhost");
        let is_same_after = |change: Change| {
            let mut connection = shop.clone();
            change(&mut connection);
            has_same_destination(&shop, &connection)
        };
        let cases: [(bool, Change); 7] = [
            (true, |it| it.name = "orders".to_owned()),
            (true, |it| it.target.database = Some("orders".to_owned())),
            (false, |it| {
                it.target.hosts[0].host = "db.example.com".to_owned()
            }),
            (false, |it| it.target.hosts[0].port = 5433),
            (false, |it| it.target.discover_hosts = true),
            (false, |it| it.target.user = Some("app".to_owned())),
            (false, |it| it.engine.0 = "mongo".to_owned()),
        ];
        for (is_same, change) in cases {
            assert_eq!(is_same_after(change), is_same);
        }
    }

    #[test]
    fn two_changes_at_once_do_not_mix() {
        let world = World::new(&[]);
        let shop = on("localhost");
        let (one, two) = (on("one.example.com"), on("two.example.com"));
        let id = shop.id;
        let saved = SavedConnections {
            secrets: Arc::new(SlowSecrets::default()),
            ..world.saved()
        };
        world.block_on(async {
            saved.store.create(shop).await.unwrap();
            let one = with_password(Connection { id, ..one }, "one");
            let two = with_password(Connection { id, ..two }, "two");
            let (one, two) = tokio::join!(saved.clone().update(one), saved.clone().update(two));
            one.and(two).unwrap();
            let (host, password) = found(&saved, id).await;
            assert_eq!(host.split('.').next(), password.as_deref());
        });
    }
}
