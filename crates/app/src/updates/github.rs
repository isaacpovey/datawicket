use std::{io, pin::Pin, sync::Arc, time::Duration};

use http_body_util::{BodyExt, Empty, Limited};
use hyper::{
    Request, StatusCode,
    body::{Buf, Bytes},
    header::USER_AGENT,
};
use hyper_rustls::HttpsConnectorBuilder;
use hyper_util::{
    client::legacy::{Client, connect::Connect},
    rt::TokioExecutor,
};
use rustls::crypto::aws_lc_rs;
use semver::Version;
use serde::Deserialize;
use thiserror::Error;
use tokio::time::{error::Elapsed, timeout};

use super::THIS_VERSION;

const REPOSITORY: &str = "isaacpovey/datawicket";
const PATIENCE: Duration = Duration::from_secs(20);
/// An answer holds the release notes and a description of every file.
const LARGEST_ANSWER: usize = 1024 * 1024;

/// Finds the newest version that is released.
pub type AskGitHub = Arc<
    dyn Fn() -> Pin<Box<dyn Future<Output = Result<Version, GitHubError>> + Send>> + Send + Sync,
>;

#[derive(Debug, Error)]
pub enum GitHubError {
    #[error("the certificates of this Mac could not be read: {0}")]
    Certificates(#[source] io::Error),
    #[error("the question could not be put together: {0}")]
    Question(#[from] hyper::http::Error),
    #[error("GitHub could not be reached: {0}")]
    Connection(#[from] hyper_util::client::legacy::Error),
    #[error("GitHub did not answer in time")]
    TooSlow(#[from] Elapsed),
    #[error("GitHub answered with status {0}")]
    Status(StatusCode),
    #[error("GitHub's answer broke off or was too long")]
    Incomplete,
    #[error("GitHub's answer is not about a release: {0}")]
    Unreadable(#[from] serde_json::Error),
    #[error("the newest release is not named after a finished version")]
    NoVersion,
}

#[derive(Deserialize)]
struct Release {
    tag_name: String,
}

/// Where a version can be downloaded. Made here, so that no answer can lead anywhere else.
pub fn release_page(version: &Version) -> String {
    format!("https://github.com/{REPOSITORY}/releases/tag/v{version}")
}

/// What this copy was made from. The GPL asks for it. `packaging/build.sh` hands over the commit.
pub fn source_page() -> String {
    let source =
        option_env!("DATAWICKET_COMMIT").unwrap_or(concat!("v", env!("CARGO_PKG_VERSION")));
    format!("https://github.com/{REPOSITORY}/tree/{source}")
}

pub async fn ask_github() -> Result<Version, GitHubError> {
    let connector = HttpsConnectorBuilder::new()
        .with_provider_and_native_roots(aws_lc_rs::default_provider())
        .map_err(GitHubError::Certificates)?
        .https_only()
        .enable_http1()
        .build();
    let asking = newest_release(connector, "https://api.github.com");
    timeout(PATIENCE, asking).await?
}

/// Says nothing about the person or their Mac. Does not follow an answer that points elsewhere.
async fn newest_release(
    connector: impl Connect + Clone + Send + Sync + 'static,
    host: &str,
) -> Result<Version, GitHubError> {
    let request = Request::get(format!("{host}/repos/{REPOSITORY}/releases/latest"))
        .header(USER_AGENT, format!("DataWicket/{THIS_VERSION}"))
        .body(Empty::<Bytes>::new())?;
    let client = Client::builder(TokioExecutor::new()).build(connector);
    let answer = client.request(request).await?;
    if answer.status() != StatusCode::OK {
        return Err(GitHubError::Status(answer.status()));
    }
    let body = Limited::new(answer.into_body(), LARGEST_ANSWER);
    let body = body.collect().await.or(Err(GitHubError::Incomplete))?;
    let release: Release = serde_json::from_reader(body.aggregate().reader())?;
    finished_version(&release.tag_name).ok_or(GitHubError::NoVersion)
}

/// Of a tag such as `v1.2.3`. What is still being tried out is not offered.
fn finished_version(tag: &str) -> Option<Version> {
    let version = Version::parse(tag.strip_prefix('v')?).ok()?;
    (version.pre.is_empty() && version.build.is_empty()).then_some(version)
}

#[cfg(test)]
mod tests {
    use hyper_util::client::legacy::connect::HttpConnector;
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };

    use super::*;

    /// What is asked, and what becomes of this answer.
    async fn ask(answer: String) -> (String, Result<Version, GitHubError>) {
        let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let host = format!("http://{}", server.local_addr().unwrap());
        let answering = async {
            let (mut stream, _) = server.accept().await.unwrap();
            let mut asked = vec![];
            while !asked.ends_with(b"\r\n\r\n") {
                asked.push(stream.read_u8().await.unwrap());
            }
            // Whoever asked may hang up before the end of an answer that is too long.
            stream.write_all(answer.as_bytes()).await.ok();
            String::from_utf8(asked).unwrap()
        };
        tokio::join!(answering, newest_release(HttpConnector::new(), &host))
    }

    fn answer(status: &str, body: &str) -> String {
        let length = body.len();
        format!("HTTP/1.1 {status}\r\ncontent-length: {length}\r\n\r\n{body}")
    }

    #[tokio::test]
    async fn sends_nothing_but_the_version_of_the_app() {
        let (asked, newest) = ask(answer("200 OK", r#"{"tag_name": "v1.2.3", "id": 1}"#)).await;
        let mut lines: Vec<_> = asked.trim_end().lines().collect();
        lines.retain(|line| !line.starts_with("host: 127.0.0.1:"));
        let agent = format!("user-agent: DataWicket/{THIS_VERSION}");
        let path = "GET /repos/isaacpovey/datawicket/releases/latest HTTP/1.1";
        assert_eq!(lines, [path, &agent]);
        assert_eq!(newest.unwrap(), Version::new(1, 2, 3));
    }

    #[tokio::test]
    async fn an_answer_that_leads_elsewhere_is_not_followed() {
        let moved = "HTTP/1.1 302 Found\r\nlocation: http://127.0.0.1:1/\r\n\r\n".to_owned();
        let (_, newest) = ask(moved).await;
        assert!(matches!(
            newest,
            Err(GitHubError::Status(StatusCode::FOUND))
        ));
    }

    #[tokio::test]
    async fn an_endless_answer_is_given_up() {
        let body = format!(r#"{{"tag_name": "{}"}}"#, "v".repeat(LARGEST_ANSWER));
        let (_, newest) = ask(answer("200 OK", &body)).await;
        assert!(matches!(newest, Err(GitHubError::Incomplete)));
    }

    #[test]
    fn only_a_finished_version_becomes_a_link() {
        assert_eq!(finished_version("v0.10.2"), Some(Version::new(0, 10, 2)));
        for tag in [
            "0.10.2",
            "v0.10",
            "v0.10.2-beta.1",
            "v0.10.2+build",
            "v1.2.3/../../../other/app",
            "v1.2.3?x",
            "https://example.com/v1.2.3",
            "",
        ] {
            assert_eq!(finished_version(tag), None, "{tag}");
        }
        assert_eq!(
            release_page(&Version::new(0, 10, 2)),
            "https://github.com/isaacpovey/datawicket/releases/tag/v0.10.2"
        );
    }
}
