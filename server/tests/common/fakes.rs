//! Servers on this machine that play what the server under test talks to.

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, Method, StatusCode, Uri};
use axum::Router;
use hangar_backup_server::outgoing::Outgoing;
use hmac::{Hmac, KeyInit as _, Mac as _};
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use sha2::{Digest as _, Sha256};
use tokio::io::{AsyncBufReadExt as _, AsyncRead, AsyncWrite, AsyncWriteExt as _, BufReader};
use tokio::net::TcpListener;
use tokio_rustls::TlsAcceptor;

/// A certificate for `localhost`.
pub struct Certificate {
    pub der: CertificateDer<'static>,
    config: Arc<rustls::ServerConfig>,
}

impl Certificate {
    pub fn new() -> Self {
        let made = rcgen::generate_simple_self_signed(vec!["localhost".to_owned()]).unwrap();
        let der = made.cert.der().clone();
        let key = PrivateKeyDer::Pkcs8(made.signing_key.serialize_der().into());
        let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
        let config = rustls::ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(vec![der.clone()], key)
            .unwrap();
        Self {
            der,
            config: Arc::new(config),
        }
    }

    pub fn trusted(&self) -> Outgoing {
        Outgoing::trusting(vec![self.der.clone()]).unwrap()
    }
}

/// One request an HTTP server got.
#[derive(Debug, Clone)]
pub struct Got {
    pub path: String,
    pub authorization: Option<String>,
    pub body: serde_json::Value,
}

#[derive(Clone)]
pub struct Web {
    pub got: Arc<Mutex<Vec<Got>>>,
    pub status: Arc<Mutex<StatusCode>>,
    pub address: SocketAddr,
}

impl Web {
    pub async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let web = Self {
            got: Arc::default(),
            status: Arc::new(Mutex::new(StatusCode::OK)),
            address: listener.local_addr().unwrap(),
        };
        let answer = |State(web): State<Self>, uri: Uri, headers: HeaderMap, body: Bytes| async move {
            let authorization = headers.get("authorization");
            web.got.lock().unwrap().push(Got {
                path: uri.to_string(),
                authorization: authorization.map(|value| value.to_str().unwrap().to_owned()),
                body: serde_json::from_slice(&body).unwrap(),
            });
            let status = *web.status.lock().unwrap();
            (status, [("location", "/elsewhere")])
        };
        let router = Router::new().fallback(answer).with_state(web.clone());
        tokio::spawn(async move { axum::serve(listener, router).await });
        web
    }

    pub fn url(&self, path: &str) -> String {
        format!("http://{}{path}", self.address)
    }

    pub fn take(&self) -> Vec<Got> {
        std::mem::take(&mut self.got.lock().unwrap())
    }

    pub fn answer(&self, status: u16) {
        *self.status.lock().unwrap() = StatusCode::from_u16(status).unwrap();
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum MailServer {
    Tls,
    StartTls,
    /// Offers no encryption.
    Plain,
    /// Refuses the password and repeats it.
    Refusing,
    /// Knows everybody but `you@`.
    Picky,
    /// Takes mail for nobody.
    Closed,
}

/// Answers one mail and gives back every line it got, also those before the encryption.
pub async fn mail_server(
    kind: MailServer,
    certificate: &Certificate,
) -> (u16, tokio::task::JoinHandle<Vec<String>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let tls = TlsAcceptor::from(certificate.config.clone());
    let running = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut lines = Vec::new();
        if matches!(
            kind,
            MailServer::Tls | MailServer::Refusing | MailServer::Picky | MailServer::Closed
        ) {
            let Ok(stream) = tls.accept(stream).await else {
                return lines;
            };
            talk(stream, kind, true, &mut lines).await;
            return lines;
        }
        if let Some(stream) = talk(stream, kind, false, &mut lines).await {
            lines.push("-- encrypted --".to_owned());
            let stream = tls.accept(stream).await.unwrap();
            talk(stream, kind, true, &mut lines).await;
        }
        lines
    });
    (port, running)
}

/// The stream comes back when the client wants to encrypt it.
async fn talk<S: AsyncRead + AsyncWrite + Unpin>(
    stream: S,
    kind: MailServer,
    encrypted: bool,
    lines: &mut Vec<String>,
) -> Option<S> {
    let mut stream = BufReader::new(stream);
    if !encrypted || kind != MailServer::StartTls {
        stream.write_all(b"220 mail ready\r\n").await.unwrap();
    }
    let mut data = false;
    loop {
        let mut line = String::new();
        if stream.read_line(&mut line).await.unwrap_or(0) == 0 {
            return None;
        }
        let line = line.trim_end().to_owned();
        lines.push(line.clone());
        let answer = match line.split(' ').next().unwrap_or_default() {
            "." if data => {
                data = false;
                "250 taken".to_owned()
            }
            _ if data => continue,
            "EHLO" if !encrypted && kind == MailServer::StartTls => {
                "250-mail\r\n250 STARTTLS".to_owned()
            }
            "EHLO" => "250-mail\r\n250-SIZE 1000\r\n250 AUTH LOGIN PLAIN".to_owned(),
            "STARTTLS" => {
                stream.write_all(b"220 go on\r\n").await.unwrap();
                return Some(stream.into_inner());
            }
            "AUTH" if kind == MailServer::Refusing => {
                format!("535 5.7.8 not with {line} or geheim")
            }
            "AUTH" => "235 welcome".to_owned(),
            "RCPT" if kind == MailServer::Closed => "550 5.7.1 nobody here".to_owned(),
            "RCPT" if kind == MailServer::Picky && line.contains("you@") => {
                "550 5.1.1 no such mailbox".to_owned()
            }
            "DATA" => {
                data = true;
                "354 go on".to_owned()
            }
            _ => "250 fine".to_owned(),
        };
        let answer = format!("{answer}\r\n");
        stream.write_all(answer.as_bytes()).await.unwrap();
    }
}

/// The request that sets it off, and the object that is there from then on.
pub type Meanwhile = ((Method, &'static str), (String, Vec<u8>));

/// A server with one bucket, `backups`, that checks every signature by itself.
#[derive(Clone)]
pub struct S3 {
    pub objects: Arc<Mutex<BTreeMap<String, Vec<u8>>>>,
    /// Paths written and deleted, in order.
    pub log: Arc<Mutex<Vec<(Method, String)>>>,
    /// Answers these before anything else, the last one first.
    pub errors: Arc<Mutex<Vec<(u16, &'static str)>>>,
    /// Somebody else puts the second there, right after the first such request below the path.
    pub meanwhile: Arc<Mutex<Option<Meanwhile>>>,
    /// The same right after it.
    pub after: Arc<Mutex<Option<Meanwhile>>>,
    /// The next request of this kind is refused.
    pub refused: Arc<Mutex<Option<(Method, String)>>>,
    /// How often a page of the list was asked for.
    pub lists: Arc<AtomicUsize>,
    pub address: SocketAddr,
}

pub const S3_USER: &str = "AKEXAMPLE";
pub const S3_SECRET: &str = "very/Secret+Key";
const S3_PAGE: usize = 3;

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn keyed(key: &[u8], text: &str) -> Vec<u8> {
    let mut mac = Hmac::<Sha256>::new_from_slice(key).unwrap();
    mac.update(text.as_bytes());
    mac.finalize().into_bytes().to_vec()
}

impl S3 {
    pub async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let s3 = Self {
            objects: Arc::default(),
            log: Arc::default(),
            errors: Arc::default(),
            meanwhile: Arc::default(),
            after: Arc::default(),
            refused: Arc::default(),
            lists: Arc::default(),
            address: listener.local_addr().unwrap(),
        };
        let answer = |State(s3): State<Self>, method, uri: Uri, headers: HeaderMap, body: Bytes| async move {
            s3.answer(method, &uri, &headers, &body)
        };
        let router = Router::new().fallback(answer).with_state(s3.clone());
        tokio::spawn(async move { axum::serve(listener, router).await });
        s3
    }

    fn is_signed(method: &Method, uri: &Uri, headers: &HeaderMap, body: &[u8]) -> bool {
        let header = |name: &str| headers.get(name).unwrap().to_str().unwrap();
        let (time, hash) = (header("x-amz-date"), header("x-amz-content-sha256"));
        let request = format!(
            "{method}\n{}\n{}\nhost:{}\nx-amz-content-sha256:{hash}\nx-amz-date:{time}\n\n\
             host;x-amz-content-sha256;x-amz-date\n{hash}",
            uri.path(),
            uri.query().unwrap_or_default(),
            header("host"),
        );
        let scope = format!("{}/home/s3/aws4_request", &time[..8]);
        let request = hex(&Sha256::digest(request));
        let text = format!("AWS4-HMAC-SHA256\n{time}\n{scope}\n{request}");
        let mut key = format!("AWS4{S3_SECRET}").into_bytes();
        for part in [&time[..8], "home", "s3", "aws4_request"] {
            key = keyed(&key, part);
        }
        let authorization = header("authorization");
        hash == hex(&Sha256::digest(body))
            && authorization.contains(&format!("Credential={S3_USER}/{scope},"))
            && authorization.ends_with(&format!("Signature={}", hex(&keyed(&key, &text))))
    }

    fn answer(
        &self,
        method: Method,
        uri: &Uri,
        headers: &HeaderMap,
        body: &[u8],
    ) -> (StatusCode, Vec<u8>) {
        let error = |status: u16, code: &str| {
            let text = format!("<Error><Code>{code}</Code></Error>");
            (StatusCode::from_u16(status).unwrap(), text.into_bytes())
        };
        if let Some((status, code)) = self.errors.lock().unwrap().pop() {
            return error(status, code);
        }
        if !Self::is_signed(&method, uri, headers, body) {
            return error(403, "SignatureDoesNotMatch");
        }
        let mut objects = self.objects.lock().unwrap();
        if uri.path() == "/backups" {
            self.lists.fetch_add(1, Ordering::SeqCst);
            return (StatusCode::OK, Self::list(&objects, uri.query().unwrap()));
        }
        let Some(path) = uri.path().strip_prefix("/backups/") else {
            return error(404, "NoSuchBucket");
        };
        let mut refused = self.refused.lock().unwrap();
        if refused
            .take_if(|(on, name)| *on == method && name == path)
            .is_some()
        {
            return error(403, "AccessDenied");
        }
        if method != Method::GET {
            let entry = (method.clone(), path.to_owned());
            self.log.lock().unwrap().push(entry);
        }
        let mut meanwhile = self.meanwhile.lock().unwrap();
        if let Some((_, (name, bytes))) =
            meanwhile.take_if(|((on, below), _)| *on == method && path.starts_with(*below))
        {
            objects.insert(name, bytes);
        }
        match method {
            Method::PUT => {
                objects.insert(path.to_owned(), body.to_vec());
                let mut after = self.after.lock().unwrap();
                if let Some((_, (name, bytes))) =
                    after.take_if(|((_, below), _)| path.starts_with(*below))
                {
                    objects.insert(name, bytes);
                }
                (StatusCode::OK, Vec::new())
            }
            Method::DELETE => {
                objects.remove(path);
                (StatusCode::NO_CONTENT, Vec::new())
            }
            _ => match objects.get(path) {
                Some(bytes) => (StatusCode::OK, bytes.clone()),
                None => error(404, "NoSuchKey"),
            },
        }
    }

    /// A few names at a time, with a token that has to be encoded.
    fn list(objects: &BTreeMap<String, Vec<u8>>, query: &str) -> Vec<u8> {
        let decoded = query
            .replace("%2F", "/")
            .replace("%2B", "+")
            .replace("%3D", "=");
        let value = |name: &str| {
            decoded
                .split('&')
                .find_map(|part| part.strip_prefix(name)?.strip_prefix('='))
        };
        assert_eq!(value("list-type"), Some("2"));
        let prefix = value("prefix").unwrap_or_default();
        let from: usize = value("continuation-token").map_or(0, |token| {
            token.strip_prefix("a+/=").unwrap().parse().unwrap()
        });
        let keys: Vec<_> = objects
            .keys()
            .filter(|key| key.starts_with(prefix))
            .collect();
        let end = (from + S3_PAGE).min(keys.len());
        let mut xml = String::from("<ListBucketResult>");
        for key in &keys[from..end] {
            xml += &format!("<Contents><Key>{key}</Key></Contents>");
        }
        if end < keys.len() {
            xml += &format!("<NextContinuationToken>a+/={end}</NextContinuationToken>");
        }
        xml += &format!(
            "<IsTruncated>{}</IsTruncated></ListBucketResult>",
            end < keys.len()
        );
        xml.into_bytes()
    }
}
