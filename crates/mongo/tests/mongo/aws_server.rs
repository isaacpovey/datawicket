use std::{
    net::Ipv4Addr,
    sync::{Arc, Mutex},
};

use datawicket_core::connection::{HostPort, Tls};
use mongodb::bson::{
    Binary, Bson, Document, deserialize_from_slice, doc, serialize_to_vec, spec::BinarySubtype,
};
use rustls::{
    ServerConfig,
    crypto::aws_lc_rs,
    pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject},
};
use tempfile::NamedTempFile;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};
use tokio_rustls::{Accept, TlsAcceptor, server::TlsStream};

use crate::{
    certificates::{Certificates, LOCAL_NAME},
    support::host,
};

pub const SIGNED_IN_AS: &str = "arn:aws:sts::123456789012:assumed-role/activity/*";

/// Speaks just enough of the MongoDB protocol to sign clients in with AWS keys, which only
/// Atlas does. It believes every signature.
pub struct AwsServer {
    pub address: HostPort,
    authority: NamedTempFile,
    commands: Arc<Mutex<Vec<Document>>>,
}

impl AwsServer {
    pub async fn start() -> Self {
        let certificates = Certificates::generate();
        let authority = NamedTempFile::new().unwrap();
        std::fs::write(authority.path(), &certificates.authority).unwrap();
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let commands = Arc::default();
        tokio::spawn(accept(listener, tls(&certificates), Arc::clone(&commands)));
        Self {
            address: host(LOCAL_NAME, port),
            authority,
            commands,
        }
    }

    pub fn trusted(&self) -> Tls {
        Tls::Verified {
            root_certificate: Some(self.authority.path().to_owned()),
        }
    }

    /// The signed requests that clients sent.
    pub fn sign_ins(&self) -> Vec<Document> {
        let commands = self.commands.lock().unwrap();
        let signed = commands
            .iter()
            .filter(|command| command.contains_key("saslContinue"));
        signed.map(payload).collect()
    }

    /// The names that clients gave themselves.
    pub fn applications(&self) -> Vec<String> {
        let commands = self.commands.lock().unwrap();
        let clients = commands
            .iter()
            .filter_map(|command| command.get_document("client").ok());
        clients
            .map(|client| {
                let application = client.get_document("application").unwrap();
                application.get_str("name").unwrap().to_owned()
            })
            .collect()
    }
}

fn tls(certificates: &Certificates) -> TlsAcceptor {
    let certificate = CertificateDer::from_pem_slice(certificates.server.as_bytes()).unwrap();
    let key = PrivateKeyDer::from_pem_slice(certificates.server_key.as_bytes()).unwrap();
    let config = ServerConfig::builder_with_provider(Arc::new(aws_lc_rs::default_provider()))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![certificate], key)
        .unwrap();
    TlsAcceptor::from(Arc::new(config))
}

async fn accept(listener: TcpListener, tls: TlsAcceptor, commands: Arc<Mutex<Vec<Document>>>) {
    while let Ok((socket, _)) = listener.accept().await {
        tokio::spawn(serve(tls.accept(socket), Arc::clone(&commands)));
    }
}

async fn serve(handshake: Accept<TcpStream>, commands: Arc<Mutex<Vec<Document>>>) {
    let mut stream = handshake.await.unwrap();
    while let Some(command) = read(&mut stream).await {
        let answer = answer(&command);
        commands.lock().unwrap().push(command);
        write(&mut stream, &answer).await;
    }
}

fn payload(command: &Document) -> Document {
    deserialize_from_slice(command.get_binary_generic("payload").unwrap()).unwrap()
}

fn answer(command: &Document) -> Document {
    let binary = |bytes| Binary {
        subtype: BinarySubtype::Generic,
        bytes,
    };
    match command.keys().next().unwrap().as_str() {
        "saslStart" => {
            let first = payload(command);
            let nonce = [first.get_binary_generic("r").unwrap().as_slice(), &[7; 32]].concat();
            let challenge = doc! { "s": binary(nonce), "h": "sts.eu-west-1.amazonaws.com" };
            let challenge = Bson::Binary(binary(serialize_to_vec(&challenge).unwrap()));
            doc! { "conversationId": 1, "done": false, "payload": challenge, "ok": 1 }
        }
        "saslContinue" => {
            doc! { "conversationId": 1, "done": true, "payload": binary(vec![]), "ok": 1 }
        }
        "buildInfo" => doc! { "version": "8.0.0", "ok": 1 },
        "connectionStatus" => doc! {
            "authInfo": { "authenticatedUsers": [{ "user": SIGNED_IN_AS, "db": "$external" }] },
            "ok": 1,
        },
        _ => doc! {
            "helloOk": true, "ismaster": true, "isWritablePrimary": true,
            "maxBsonObjectSize": 16_777_216, "maxMessageSizeBytes": 48_000_000,
            "maxWriteBatchSize": 100_000, "minWireVersion": 0, "maxWireVersion": 25, "ok": 1,
        },
    }
}

/// Length, request id, id answered to, and the code of the only message kind in use.
const HEADER: usize = 16;
const MESSAGE: i32 = 2013;
/// Four bytes of flags, and the kind of the section that follows.
const BEFORE_DOCUMENT: usize = 5;

/// `None` once the client hangs up.
async fn read(stream: &mut TlsStream<TcpStream>) -> Option<Document> {
    let length = usize::try_from(stream.read_i32_le().await.ok()?).unwrap();
    let mut rest = vec![0; length - size_of::<i32>()];
    stream.read_exact(&mut rest).await.ok()?;
    let document = &rest[HEADER - size_of::<i32>() + BEFORE_DOCUMENT..];
    Some(deserialize_from_slice(document).unwrap())
}

async fn write(stream: &mut TlsStream<TcpStream>, answer: &Document) {
    let body = serialize_to_vec(answer).unwrap();
    let length = i32::try_from(HEADER + BEFORE_DOCUMENT + body.len()).unwrap();
    let header = [length, 0, 0, MESSAGE].map(i32::to_le_bytes).concat();
    let message = [&header[..], &[0; BEFORE_DOCUMENT], &body].concat();
    // The client may have gone
    stream.write_all(&message).await.unwrap_or(());
    stream.flush().await.unwrap_or(());
}
