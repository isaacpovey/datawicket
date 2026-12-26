//! Tests against real servers. They need Docker.

mod catalog;
mod console;
mod edited_values;
mod edits;
mod generated;
mod ignored_cancel;
mod in_session;
mod labels;
mod late_cancel;
mod memory;
mod notices;
mod preview;
mod preview_bounds;
mod read_only;
mod relay;
mod run;
mod schema;
mod server;
mod sign_in;
mod stale_edits;
mod statement;
mod tls;
mod types;
mod unnamed;
mod waiting;

macro_rules! on_each_version {
    ($($test:ident),+ $(,)?) => {
        mod postgres_14 {
            $(#[tokio::test(flavor = "multi_thread")]
            async fn $test() {
                super::$test(crate::integration::server::Server::start("14").await).await;
            })+
        }

        mod postgres_18 {
            $(#[tokio::test(flavor = "multi_thread")]
            async fn $test() {
                super::$test(crate::integration::server::Server::start("18").await).await;
            })+
        }
    };
}

use on_each_version;
