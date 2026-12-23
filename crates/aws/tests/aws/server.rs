use std::sync::{Arc, Mutex};

use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};

/// Answers on loopback in place of AWS, and keeps the requests.
pub struct FakeAws {
    pub url: String,
    requests: Arc<Mutex<Vec<String>>>,
}

#[derive(Clone, Copy)]
pub struct Answer {
    pub status: &'static str,
    pub body: &'static str,
}

/// What each service says. SSO is asked with `GET` and STS with `POST`.
#[derive(Clone, Copy)]
pub struct Answers {
    pub sso: Answer,
    pub sts: Answer,
}

pub const SSO_KEYS: Answer = Answer {
    status: "200 OK",
    body: r#"{"roleCredentials": {"accessKeyId": "SSOKEY", "secretAccessKey": "sso-secret",
        "sessionToken": "sso-session", "expiration": 4102444800000}}"#,
};

pub const STS_KEYS: Answer = Answer {
    status: "200 OK",
    body: "<AssumeRoleResponse xmlns=\"https://sts.amazonaws.com/doc/2011-06-15/\">
        <AssumeRoleResult><Credentials><AccessKeyId>ROLEKEY</AccessKeyId>
        <SecretAccessKey>role-secret</SecretAccessKey><SessionToken>role-session</SessionToken>
        <Expiration>2100-01-01T00:00:00Z</Expiration></Credentials></AssumeRoleResult>
        </AssumeRoleResponse>",
};

impl FakeAws {
    pub async fn start(answers: Answers) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let requests = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&requests);
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let request = answer(stream, answers).await;
                seen.lock().unwrap().push(request);
            }
        });
        Self { url, requests }
    }

    pub fn requests(&self) -> Vec<String> {
        self.requests.lock().unwrap().clone()
    }
}

async fn answer(mut stream: TcpStream, answers: Answers) -> String {
    let request = read_request(&mut stream).await;
    let Answer { status, body } = match request.starts_with("GET ") {
        true => answers.sso,
        false => answers.sts,
    };
    let response = format!(
        "HTTP/1.1 {status}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(response.as_bytes()).await.unwrap();
    request
}

async fn read_request(stream: &mut TcpStream) -> String {
    let mut request = Vec::new();
    loop {
        let read = stream.read_buf(&mut request).await.unwrap();
        let text = String::from_utf8_lossy(&request);
        if read == 0 || is_complete(&text) {
            return text.into_owned();
        }
    }
}

fn is_complete(request: &str) -> bool {
    let Some((head, body)) = request.split_once("\r\n\r\n") else {
        return false;
    };
    let length = head
        .lines()
        .filter_map(|line| line.split_once(": "))
        .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
        .map_or(0, |(_, length)| length.parse().unwrap());
    body.len() >= length
}
