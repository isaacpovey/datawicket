//! Tests against real servers. They need Docker, `ssh` and `ssh-keygen`.

mod bastion;
mod browse;
mod catalog;
mod cells;
mod edits;
mod indexed_sort;
mod indexes;
mod limits;
mod preview;
mod relay;
mod rights;
mod script;
mod server;
mod session;
mod shell;
mod sign_in;
mod ssh;
mod tls;
mod views;

macro_rules! on_each_version {
    ($($test:ident),+ $(,)?) => {
        mod mongo_6 {
            $(#[tokio::test(flavor = "multi_thread")]
            async fn $test() {
                super::$test("6").await;
            })+
        }

        mod mongo_8 {
            $(#[tokio::test(flavor = "multi_thread")]
            async fn $test() {
                super::$test("8").await;
            })+
        }
    };
}

use on_each_version;
