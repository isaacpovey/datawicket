use std::sync::Arc;

use datawicket_core::connection::{Connection, ConnectionId, SignIn};
use datawicket_runtime::ConnectionError;
use datawicket_secrets::{SavedPassword, Secrets, SecretsError};
use datawicket_store::{Connections, StoreError};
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
    /// Two changes at once could leave the password of one with the host of the other. So this
    /// is the one lock that is held while waiting for something.
    changing: Arc<Mutex<()>>,
    unfinished: TaskTracker,
}

pub struct NewConnection {
    pub connection: Connection,
    pub password: Option<SecretString>,
}

/// What a form makes of a connection.
pub struct EditedConnection {
    /// As it was saved when the form opened.
    pub before: Connection,
    pub now: Connection,
    /// `None` keeps the saved one, if it is for the same destination.
    pub password: Option<SecretString>,
}

impl EditedConnection {
    /// The sidebar can rename and move a connection while its form is open, so both stay as they
    /// are saved unless the form changed them. `None` when something else has changed.
    fn on_top_of(&self, saved: &Connection) -> Option<Connection> {
        let Self { before, now, .. } = self;
        let has_same_settings = *before
            == Connection {
                name: before.name.clone(),
                folder: before.folder,
                position: before.position,
                ..saved.clone()
            };
        has_same_settings.then(|| Connection {
            name: match now.name == before.name {
                true => saved.name.clone(),
                false => now.name.clone(),
            },
            folder: match now.folder == before.folder {
                true => saved.folder,
                false => now.folder,
            },
            ..now.clone()
        })
    }
}

/// A password that was saved or typed for one of them may be sent to the other.
pub fn has_same_destination(one: &Connection, other: &Connection) -> bool {
    let destination = |it: &Connection| {
        let target = it.target.clone();
        (
            it.engine.clone(),
            target.hosts,
            target.reader.and_then(|reader| match reader.source {
                datawicket_core::connection::ReaderSource::Address(host) => Some(host),
                datawicket_core::connection::ReaderSource::Saved(_) => None,
            }),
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

    pub async fn delete(self, id: ConnectionId) -> Result<(), AppError> {
        let _changing = self.changing.lock().await;
        self.change_both((id, None), self.store.delete(id)).await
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

    pub async fn update(self, edited: EditedConnection) -> Result<(), AppError> {
        let id = edited.now.id;
        let _changing = self.changing.lock().await;
        let saved = self.load(id).await?;
        let connection = edited
            .on_top_of(&saved)
            .ok_or(AppError::ConnectionChangedMeanwhile)?;
        if edited.password.is_none() && keeps_password(&saved, &connection) {
            return self
                .store
                .update(connection)
                .await
                .map_err(AppError::ConnectionsNotChanged);
        }
        self.change_both((id, edited.password), self.store.update(connection))
            .await
    }

    async fn load(&self, id: ConnectionId) -> Result<Connection, AppError> {
        self.store
            .load(id)
            .await
            .map_err(AppError::ConnectionsNotChanged)
    }

    async fn add(&self, new: NewConnection) -> Result<(), AppError> {
        let id = new.connection.id;
        self.change_both((id, new.password), self.store.create(new.connection))
            .await
    }

    /// Changes both or neither. The password goes first: once the settings are saved, nothing can
    /// fail any more, and a password without a connection could not be found again.
    async fn change_both(
        &self,
        (id, password): (ConnectionId, Option<SecretString>),
        settings: impl Future<Output = Result<(), StoreError>>,
    ) -> Result<(), AppError> {
        let old_password = self.secrets.get(id).await?;
        self.set_password(id, password).await?;
        let Err(error) = settings.await else {
            return Ok(());
        };
        let still_needed = old_password.filter(|_| !matches!(error, StoreError::NotFound));
        self.set_password(id, still_needed).await?;
        Err(AppError::ConnectionsNotChanged(error))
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
    use datawicket_core::connection::{Environment, Folder, FolderId, HostPort, Target};
    use datawicket_store::{Item, MoveItem};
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

    #[test]
    fn a_password_is_bound_to_both_addresses() {
        use datawicket_core::connection::{Reader, ReaderSource};
        let writer = on("writer.example.com");
        let mut paired = writer.clone();
        paired.target.reader = Some(Reader {
            source: ReaderSource::Address(on("reader.example.com").target.hosts.remove(0)),
            fallback: false,
        });
        assert!(!has_same_destination(&writer, &paired));
        paired.target.reader.as_mut().unwrap().source =
            ReaderSource::Saved(ConnectionId::generate());
        assert!(has_same_destination(&writer, &paired));
    }

    fn with_password(connection: Connection, password: &str) -> NewConnection {
        NewConnection {
            connection,
            password: Some(password.into()),
        }
    }

    fn edited(before: &Connection, now: Connection, password: Option<&str>) -> EditedConnection {
        EditedConnection {
            before: before.clone(),
            now,
            password: password.map(Into::into),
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
            let edited = edited(&shop, shop.clone(), Some("hunter2"));
            let updated = saved.clone().update(edited).await;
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
        let id = shop.id;
        let changed = Connection {
            id,
            folder: Some(FolderId::generate()),
            ..on("db.example.com")
        };
        world.block_on(async {
            let created = saved.clone().create(with_password(shop.clone(), "hunter2"));
            created.await.unwrap();
            let edited = edited(&shop, changed, Some("sesame"));
            assert!(saved.clone().update(edited).await.is_err());
            let expected = ("localhost".to_owned(), Some("hunter2".to_owned()));
            assert_eq!(found(&saved, id).await, expected);
        });
    }

    #[test]
    fn a_failed_delete_keeps_the_password() {
        let world = World::new(&[]);
        let saved = world.saved();
        let shop = on("localhost");
        let id = shop.id;
        world.block_on(async {
            let created = saved.clone().create(with_password(shop, "hunter2"));
            created.await.unwrap();
            world.refuse_changes_to("connections");
            assert!(saved.clone().delete(id).await.is_err());
            let expected = ("localhost".to_owned(), Some("hunter2".to_owned()));
            assert_eq!(found(&saved, id).await, expected);
        });
    }

    #[test]
    fn a_form_from_before_another_change_is_not_saved() {
        let world = World::new(&[]);
        let saved = world.saved();
        let shop = on("localhost");
        let id = shop.id;
        let elsewhere = Connection {
            id,
            ..on("db.example.com")
        };
        let late = Connection {
            name: "orders".to_owned(),
            ..shop.clone()
        };
        world.block_on(async {
            let created = saved.clone().create(with_password(shop.clone(), "hunter2"));
            created.await.unwrap();
            let first = edited(&shop, elsewhere, Some("sesame"));
            saved.clone().update(first).await.unwrap();
            let updated = saved.clone().update(edited(&shop, late, None)).await;
            assert!(matches!(updated, Err(AppError::ConnectionChangedMeanwhile)));
            let expected = ("db.example.com".to_owned(), Some("sesame".to_owned()));
            assert_eq!(found(&saved, id).await, expected);
        });
    }

    #[test]
    fn a_form_leaves_a_new_name_and_folder_alone() {
        let world = World::new(&[]);
        let saved = world.saved();
        let shop = on("localhost");
        let id = shop.id;
        let folder = Folder {
            id: FolderId::generate(),
            parent: None,
            name: "old".to_owned(),
            position: 0,
        };
        let in_folder = Some(folder.id);
        let now = Connection {
            environment: Environment::Staging,
            ..shop.clone()
        };
        world.block_on(async {
            saved.store.create(shop.clone()).await.unwrap();
            saved.store.create_folder(folder).await.unwrap();
            let to = MoveItem {
                item: Item::Connection(id),
                folder: in_folder,
                position: LAST,
            };
            saved.store.move_to(to).await.unwrap();
            let renamed = saved.clone().rename(id, "orders".to_owned());
            renamed.await.unwrap();
            let update = saved.clone().update(edited(&shop, now, None));
            update.await.unwrap();
            let found = saved.store.load(id).await.unwrap();
            assert_eq!(found.name, "orders");
            assert_eq!(found.folder, in_folder);
            assert_eq!(found.environment, Environment::Staging);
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

            let update = |now| saved.clone().update(edited(&shop, now, None));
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
            saved.store.create(shop.clone()).await.unwrap();
            let one = edited(&shop, Connection { id, ..one }, Some("one"));
            let two = edited(&shop, Connection { id, ..two }, Some("two"));
            let (one, two) = tokio::join!(saved.clone().update(one), saved.clone().update(two));
            assert_ne!(one.is_ok(), two.is_ok());
            let (host, password) = found(&saved, id).await;
            assert_eq!(host.split('.').next(), password.as_deref());
        });
    }
}
