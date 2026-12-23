use datawicket_core::connection::Connection;

use super::{
    bastion::Bastion,
    on_each_version,
    server::{Access, Server, ready},
};
use crate::support::{direct, host, ssh, target};

on_each_version!(through_an_ssh_server);

/// The database listens where only the SSH server can reach it, under a name that does not
/// resolve here.
async fn through_an_ssh_server(version: &str) {
    let server = Server::launch(version, Access::LocalOnly).await;
    let bastion = Bastion::in_front_of(&server).await;
    let connection = Connection {
        route: ssh(),
        ..direct(target(vec![host("db.activity.example", 27017)]))
    };
    let session = ready(connection, Some(bastion.local_address)).await;
    let info = session.server().await.unwrap();
    assert_eq!(info.version.split('.').next(), Some(version));
}
