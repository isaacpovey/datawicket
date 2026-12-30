//! Tests against real servers. They need Docker.

mod browse;
mod catalog;
mod console;
mod edits;
mod labels;
mod preview;
mod run;
mod server;
mod sign_in;
mod statements;
mod stops;
mod types;

/// The oldest and the newest version that Microsoft supports.
macro_rules! on_each_version {
    ($($test:ident),+ $(,)?) => {
        mod sql_server_2017 {
            $(#[tokio::test(flavor = "multi_thread")]
            async fn $test() {
                super::$test(crate::integration::server::Server::start("2017-latest").await).await;
            })+
        }

        mod sql_server_2025 {
            $(#[tokio::test(flavor = "multi_thread")]
            async fn $test() {
                super::$test(crate::integration::server::Server::start("2025-latest").await).await;
            })+
        }
    };
}

use on_each_version;
