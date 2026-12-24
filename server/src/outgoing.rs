//! Connections the server opens itself, for notices and the second copy. The admin names where they
//! lead, so of what a web server answers only the status reaches the web interface. A mail server's
//! refusal is shown to the admin in its own words, shortened and without the password
//! (`notices::mail`), and never logged. No redirect is ever followed. The system's root certificates
//! decide whom TLS trusts. Without TLS only addresses of the own network are reached: a token must
//! not cross the internet readable.

use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use http_body_util::{BodyExt as _, Full, Limited};
use hyper::body::Bytes;
use hyper::client::conn::http1::{self, SendRequest};
use hyper::header::{HeaderMap, HeaderValue, HOST};
use hyper::{Request, Uri};
use hyper_util::rt::TokioIo;
use rustls::pki_types::{CertificateDer, InvalidDnsNameError, ServerName};
use rustls::{ClientConfig, RootCertStore};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpStream;
use tokio::sync::OnceCell;
use tokio_rustls::TlsConnector;

/// For one address of a host.
const CONNECT_LIMIT: Duration = Duration::from_secs(10);
const MAX_URL_BYTES: usize = 2000;

/// None of these texts holds an address, a token or what the other side answered.
#[derive(Debug, thiserror::Error)]
pub enum OutgoingError {
    #[error("the system has no root certificates")]
    NoRoots,
    #[error("the name of the server was not found")]
    Lookup,
    #[error("without encryption only a server in the own network is reached; use https")]
    Unencrypted,
    #[error("this address is not allowed")]
    Forbidden,
    #[error("the server cannot be reached: {0}")]
    Connect(io::Error),
    #[error("no encrypted connection: {0}")]
    Tls(io::Error),
    #[error("the server took too long")]
    Timeout,
    #[error("the connection broke: {0}")]
    Http(#[from] hyper::Error),
    #[error("the connection broke: {0}")]
    Broken(io::Error),
    #[error("the answer is too long")]
    TooLong,
    #[error("the server answered with a redirect, which is not followed")]
    Redirect,
    #[error("the server answered with status {0}")]
    Status(u16),
}

pub trait Stream: AsyncRead + AsyncWrite + Send + Unpin {}
impl<T: AsyncRead + AsyncWrite + Send + Unpin> Stream for T {}
pub type BoxStream = Box<dyn Stream>;

#[derive(Clone, Default)]
pub struct Outgoing {
    tls: Arc<OnceCell<Arc<ClientConfig>>>,
}

impl Outgoing {
    /// Trusts these authorities and no other.
    pub fn trusting(authorities: Vec<CertificateDer<'static>>) -> Result<Self, rustls::Error> {
        let config = client_config(authorities)?;
        Ok(Self {
            tls: Arc::new(OnceCell::new_with(Some(config))),
        })
    }

    async fn config(&self) -> Result<Arc<ClientConfig>, OutgoingError> {
        let load = || async {
            // Reads files, once in the life of the server.
            let found = tokio::task::spawn_blocking(rustls_native_certs::load_native_certs)
                .await
                .map_err(|_| OutgoingError::NoRoots)?;
            if found.certs.is_empty() {
                return Err(OutgoingError::NoRoots);
            }
            client_config(found.certs).map_err(|_| OutgoingError::NoRoots)
        };
        self.tls.get_or_try_init(load).await.cloned()
    }

    /// A connection that is not encrypted yet. `public`: also to the internet, for a caller that
    /// encrypts it before anything secret goes out.
    pub async fn connect(
        &self,
        host: &str,
        port: u16,
        public: bool,
    ) -> Result<TcpStream, OutgoingError> {
        let host = host.trim_start_matches('[').trim_end_matches(']');
        let found = tokio::time::timeout(CONNECT_LIMIT, tokio::net::lookup_host((host, port)))
            .await
            .map_err(|_| OutgoingError::Timeout)?
            .map_err(|_| OutgoingError::Lookup)?;
        let mut failure = OutgoingError::Lookup;
        for address in found {
            match reach(address.ip()) {
                Reach::Never => failure = OutgoingError::Forbidden,
                Reach::Internet if !public => failure = OutgoingError::Unencrypted,
                // The very address that was looked at, so a name cannot lead elsewhere meanwhile.
                Reach::Internet | Reach::OwnNetwork => match open(address).await {
                    Ok(stream) => return Ok(stream),
                    Err(error) => failure = error,
                },
            }
        }
        Err(failure)
    }

    pub async fn encrypt(
        &self,
        host: &str,
        stream: impl Stream + 'static,
    ) -> Result<BoxStream, OutgoingError> {
        let host = host.trim_start_matches('[').trim_end_matches(']');
        let name = ServerName::try_from(host.to_owned())
            .map_err(|_: InvalidDnsNameError| OutgoingError::Lookup)?;
        let connector = TlsConnector::from(self.config().await?);
        let encrypted = tokio::time::timeout(CONNECT_LIMIT, connector.connect(name, stream))
            .await
            .map_err(|_| OutgoingError::Timeout)?
            .map_err(OutgoingError::Tls)?;
        Ok(Box::new(encrypted))
    }

    /// Opens nothing before the first request.
    pub fn site(&self, address: Address) -> Site {
        Site {
            out: self.clone(),
            address,
            sender: None,
        }
    }
}

/// TLS 1.2 as well: mail servers and storage boxes often know nothing newer. The server's own side
/// takes only 1.3.
fn client_config(
    authorities: Vec<CertificateDer<'static>>,
) -> Result<Arc<ClientConfig>, rustls::Error> {
    let mut roots = RootCertStore::empty();
    roots.add_parsable_certificates(authorities);
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let config = ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13, &rustls::version::TLS12])?
        .with_root_certificates(roots)
        .with_no_client_auth();
    Ok(Arc::new(config))
}

async fn open(address: SocketAddr) -> Result<TcpStream, OutgoingError> {
    let stream = tokio::time::timeout(CONNECT_LIMIT, TcpStream::connect(address))
        .await
        .map_err(|_| OutgoingError::Timeout)?
        .map_err(OutgoingError::Connect)?;
    stream.set_nodelay(true).map_err(OutgoingError::Connect)?;
    Ok(stream)
}

#[derive(Debug, PartialEq, Eq)]
enum Reach {
    OwnNetwork,
    Internet,
    /// Among them the addresses under which clouds hand out their credentials.
    Never,
}

/// The one such address that looks like one of the own network.
const AWS_METADATA: Ipv6Addr = Ipv6Addr::new(0xfd00, 0xec2, 0, 0, 0, 0, 0, 0x254);

/// The IPv4 address behind one of NAT64 (RFC 6052): a gateway in the own network leads there.
fn behind_nat64(ip: Ipv6Addr) -> Option<Ipv4Addr> {
    let [0x64, 0xff9b, 0, 0, 0, 0, high, low] = ip.segments() else {
        return None;
    };
    let ([a, b], [c, d]) = (high.to_be_bytes(), low.to_be_bytes());
    Some(Ipv4Addr::new(a, b, c, d))
}

/// Between a provider and its customers (RFC 6598), and what Tailscale gives its devices: nobody on
/// the internet has one.
fn is_shared(ip: Ipv4Addr) -> bool {
    let [first, second, ..] = ip.octets();
    first == 100 && (64..128).contains(&second)
}

fn reach(address: IpAddr) -> Reach {
    let address = match address.to_canonical() {
        IpAddr::V6(ip) => behind_nat64(ip).map_or(IpAddr::V6(ip), IpAddr::V4),
        address => address,
    };
    let (own, never) = match address {
        IpAddr::V4(ip) => (
            ip.is_private() || ip.is_loopback() || is_shared(ip),
            ip.is_link_local()
                // "This network": to some systems it is the machine itself.
                || ip.octets()[0] == 0
                || ip.is_multicast()
                || ip.is_broadcast(),
        ),
        IpAddr::V6(ip) => (
            ip.is_unique_local() || ip.is_loopback(),
            ip.is_unicast_link_local()
                || ip.is_unspecified()
                || ip.is_multicast()
                || ip == AWS_METADATA,
        ),
    };
    match (never, own) {
        (true, _) => Reach::Never,
        (_, true) => Reach::OwnNetwork,
        _ => Reach::Internet,
    }
}

/// An `http` or `https` address without a user in it.
#[derive(Clone, PartialEq, Eq)]
pub struct Address {
    pub tls: bool,
    pub host: String,
    pub port: u16,
    /// For the header `Host`.
    pub authority: String,
    /// With the query, at least `/`.
    pub path: String,
}

impl Address {
    pub fn parse(text: &str) -> Option<Self> {
        let plain = text.len() <= MAX_URL_BYTES && text.bytes().all(|byte| byte.is_ascii_graphic());
        if !plain || text.contains('#') {
            return None;
        }
        let uri: Uri = text.parse().ok()?;
        let tls = match uri.scheme_str()? {
            "https" => true,
            "http" => false,
            _ => return None,
        };
        let authority = uri.authority()?;
        if authority.as_str().contains('@') || authority.host().is_empty() {
            return None;
        }
        // `host:` and `host:99999` read as no port at all.
        let port = match authority.as_str().strip_prefix(authority.host())? {
            "" => None,
            _ => Some(authority.port_u16().filter(|port| *port > 0)?),
        };
        Some(Self {
            tls,
            host: authority.host().to_owned(),
            port: port.unwrap_or(if tls { 443 } else { 80 }),
            authority: authority.as_str().to_owned(),
            path: uri
                .path_and_query()
                .map_or("/", |path| path.as_str())
                .to_owned(),
        })
    }
}

pub struct Answer {
    pub status: u16,
    pub headers: HeaderMap,
    pub body: Bytes,
}

impl Answer {
    /// For whoever only needs to know that it was taken.
    pub fn accepted(self) -> Result<Self, OutgoingError> {
        match self.status {
            200..=299 => Ok(self),
            300..=399 => Err(OutgoingError::Redirect),
            status => Err(OutgoingError::Status(status)),
        }
    }
}

/// One server, over one connection that stays open between requests.
pub struct Site {
    out: Outgoing,
    pub address: Address,
    sender: Option<SendRequest<Full<Bytes>>>,
}

impl Site {
    async fn sender(&self) -> Result<SendRequest<Full<Bytes>>, OutgoingError> {
        let Address {
            host, port, tls, ..
        } = &self.address;
        let stream = self.out.connect(host, *port, *tls).await?;
        let stream: BoxStream = match tls {
            true => self.out.encrypt(host, stream).await?,
            false => Box::new(stream),
        };
        let (sender, connection) = http1::handshake(TokioIo::new(stream)).await?;
        // Ends when the sender is dropped. Its error also reaches the request.
        tokio::spawn(async move {
            let _ = connection.await;
        });
        Ok(sender)
    }

    /// Sends one request and reads the whole answer, all within `limit`. A request over a
    /// connection that turns out to be closed goes out a second time, so it must be one that may
    /// arrive twice.
    pub async fn send(
        &mut self,
        mut request: Request<Bytes>,
        max_answer: usize,
        limit: Duration,
    ) -> Result<Answer, OutgoingError> {
        let host = HeaderValue::from_str(&self.address.authority);
        let host = host.map_err(|_| OutgoingError::Lookup)?;
        request.headers_mut().insert(HOST, host);
        let exchange = async {
            if let Some(mut sender) = self.sender.take() {
                if sender.ready().await.is_ok() {
                    match exchange(&mut sender, request.clone(), max_answer).await {
                        Err(OutgoingError::Http(error)) if is_stale(&error) => {}
                        Err(error) => return Err(error),
                        Ok(answer) => return Ok((answer, sender)),
                    }
                }
            }
            let mut sender = self.sender().await?;
            let answer = exchange(&mut sender, request, max_answer).await?;
            Ok((answer, sender))
        };
        let (answer, sender) = tokio::time::timeout(limit, exchange)
            .await
            .map_err(|_| OutgoingError::Timeout)??;
        self.sender = Some(sender);
        Ok(answer)
    }
}

/// The other side closed the connection while nothing went over it.
fn is_stale(error: &hyper::Error) -> bool {
    error.is_canceled() || error.is_closed() || error.is_incomplete_message()
}

async fn exchange(
    sender: &mut SendRequest<Full<Bytes>>,
    request: Request<Bytes>,
    max_answer: usize,
) -> Result<Answer, OutgoingError> {
    let answer = sender.send_request(request.map(Full::new)).await?;
    let (head, body) = answer.into_parts();
    let body = Limited::new(body, max_answer)
        .collect()
        .await
        .map_err(|error| match error.downcast::<hyper::Error>() {
            Ok(error) => OutgoingError::Http(*error),
            Err(_) => OutgoingError::TooLong,
        })?;
    Ok(Answer {
        status: head.status.as_u16(),
        headers: head.headers,
        body: body.to_bytes(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_are_read_whole_or_not_at_all() {
        let read = |text| {
            let address = Address::parse(text)?;
            Some((address.tls, address.host, address.port, address.path))
        };
        let expected =
            |tls, host: &str, port, path: &str| Some((tls, host.to_owned(), port, path.to_owned()));
        assert_eq!(read("https://ntfy.sh"), expected(true, "ntfy.sh", 443, "/"));
        assert_eq!(
            read("http://10.0.0.2:8080/a?b=c"),
            expected(false, "10.0.0.2", 8080, "/a?b=c")
        );
        assert_eq!(read("https://[::1]:1/"), expected(true, "[::1]", 1, "/"));
        for wrong in [
            "",
            "ntfy.sh",
            "ftp://nas/",
            "https://",
            "https://user:secret@host/",
            "https://host:/",
            "https://host:0/",
            "https://host:99999/",
            "https://host/#x",
            "https://host/a b",
            "https://host/\r\nX: y",
            "https://höst/",
        ] {
            assert!(Address::parse(wrong).is_none(), "{wrong:?}");
        }
    }

    #[test]
    fn some_addresses_are_never_reached() {
        for (address, expected) in [
            ("127.0.0.1", Reach::OwnNetwork),
            ("192.168.1.2", Reach::OwnNetwork),
            ("::ffff:10.0.0.1", Reach::OwnNetwork),
            ("fd12::1", Reach::OwnNetwork),
            ("1.1.1.1", Reach::Internet),
            ("2606:4700::1", Reach::Internet),
            ("169.254.169.254", Reach::Never),
            ("::ffff:169.254.169.254", Reach::Never),
            ("fe80::1", Reach::Never),
            ("fd00:ec2::254", Reach::Never),
            ("0.0.0.0", Reach::Never),
            ("0.1.2.3", Reach::Never),
            // Tailscale, and not one more than its range.
            ("100.64.0.1", Reach::OwnNetwork),
            ("100.127.255.254", Reach::OwnNetwork),
            ("100.63.255.255", Reach::Internet),
            ("100.128.0.1", Reach::Internet),
            ("::ffff:100.64.0.1", Reach::OwnNetwork),
            ("64:ff9b::192.168.1.2", Reach::OwnNetwork),
            ("64:ff9b::127.0.0.1", Reach::OwnNetwork),
            ("64:ff9b::169.254.169.254", Reach::Never),
            ("64:ff9b::0.0.0.0", Reach::Never),
            ("64:ff9b::1.1.1.1", Reach::Internet),
        ] {
            assert_eq!(reach(address.parse().unwrap()), expected, "{address}");
        }
    }
}
