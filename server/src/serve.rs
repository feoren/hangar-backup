//! The connection loop: TLS, deadlines for slow clients, a limit of connections, and an end that
//! lets requests finish.

use std::future::Future;
use std::net::IpAddr;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::Request;
use axum::http::HeaderMap;
use axum::Router;
use hyper::body::Incoming;
use hyper::server::conn::http1;
use hyper_util::rt::{TokioIo, TokioTimer};
use hyper_util::service::TowerToHyperService;
use rustls::ServerConfig;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpListener;
use tokio::sync::{mpsc, watch, Semaphore};
use tokio::task::JoinSet;
use tokio_rustls::TlsAcceptor;

use crate::app::App;
use crate::http::{self, Client};
use crate::limits::{Pace, Peers, WriteDeadline};

/// Open connections at once; more wait until one closes.
const MAX_CONNECTIONS: usize = 1024;
/// So one address cannot take them all. Not tight: behind Docker Desktop and some routers every
/// client has the same one. A reverse proxy is one address by nature and limits by itself.
pub const MAX_PER_ADDRESS: usize = 256;
/// Also how long an idle connection stays open.
const HEADER_TIMEOUT: Duration = Duration::from_secs(15);
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
/// Headers are read into this; a request has few of them.
const MAX_BUFFER_BYTES: usize = 64 * 1024;
const STOP_TIMEOUT: Duration = Duration::from_secs(10);

/// Serves until `stop` is ready. Without `tls` a reverse proxy stands in front.
pub async fn serve(
    app: Arc<App>,
    listener: TcpListener,
    tls: Option<Arc<ServerConfig>>,
    stop: impl Future<Output = ()>,
) {
    let router = http::router(app.clone());
    // What goes on by itself. All of it ends with `stopping`.
    let mut background = JoinSet::new();
    let own = app.clone();
    background.spawn(async move { own.keep_house().await });
    let own = app.clone();
    background.spawn(async move { own.watch_over().await });
    let own = app.clone();
    background.spawn(async move { own.measure_devices().await });
    let own = app.clone();
    background.spawn(async move { own.send_notices().await });
    let own = app.clone();
    background.spawn(async move { own.check_store().await });
    let own = app.clone();
    background.spawn(async move { own.copy_store().await });
    let own = app.clone();
    background.spawn(async move { own.send_heartbeats().await });
    let own = app.clone();
    background.spawn(async move { own.look_for_versions().await });
    let acceptor = tls.map(TlsAcceptor::from);
    let slots = Arc::new(Semaphore::new(MAX_CONNECTIONS));
    let peers = Peers::new(match acceptor {
        Some(_) => MAX_PER_ADDRESS,
        None => MAX_CONNECTIONS,
    });
    // Closes when the last connection has dropped its sender.
    let (alive, mut connections) = mpsc::channel::<()>(1);
    tokio::pin!(stop);
    loop {
        let accept = async {
            let slot = slots.clone().acquire_owned().await;
            (slot, listener.accept().await)
        };
        let (slot, stream, peer) = tokio::select! {
            () = &mut stop => break,
            (slot, accepted) = accept => match accepted {
                Ok((stream, peer)) => (slot, stream, peer.ip()),
                Err(error) => {
                    // Out of file handles, most likely: give connections time to close.
                    eprintln!("error: accepting a connection: {error}");
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    continue;
                }
            },
        };
        let Some(place) = peers.take(peer) else {
            continue;
        };
        let pace = Pace::new(app.paces.patience, app.paces.answers);
        let stream = WriteDeadline::new(stream, pace);
        let (router, acceptor, alive) = (router.clone(), acceptor.clone(), alive.clone());
        let stopping = app.stopping.subscribe();
        // Anybody else could name any address and so get around the limits per address.
        let forwarded = app.trusted_proxies.contains(peer);
        tokio::spawn(async move {
            let (_slot, _place, _alive) = (slot, place, alive);
            match acceptor {
                // A proxy reaches this port, and it appends to the header.
                None => connection(stream, router, peer, forwarded, stopping).await,
                Some(acceptor) => {
                    let handshake =
                        tokio::time::timeout(HANDSHAKE_TIMEOUT, acceptor.accept(stream));
                    if let Ok(Ok(stream)) = handshake.await {
                        connection(stream, router, peer, false, stopping).await;
                    }
                }
            }
        });
    }
    drop((listener, alive));
    app.stopping.send_replace(true);
    if tokio::time::timeout(STOP_TIMEOUT, connections.recv())
        .await
        .is_err()
    {
        eprintln!("stopping with requests still open");
    }
    // Their errors are already in the log.
    while background.join_next().await.is_some() {}
}

async fn connection(
    stream: impl AsyncRead + AsyncWrite + Unpin + Send + 'static,
    router: Router,
    peer: IpAddr,
    trust_forwarded: bool,
    mut stopping: watch::Receiver<bool>,
) {
    let service = tower::service_fn(move |request: axum::http::Request<Incoming>| {
        let mut request: Request = request.map(axum::body::Body::new);
        let forwarded = trust_forwarded
            .then(|| forwarded_for(request.headers()))
            .flatten();
        request
            .extensions_mut()
            .insert(Client(forwarded.unwrap_or(peer)));
        tower::ServiceExt::oneshot(router.clone(), request)
    });
    let connection = http1::Builder::new()
        .timer(TokioTimer::new())
        .header_read_timeout(HEADER_TIMEOUT)
        .max_buf_size(MAX_BUFFER_BYTES)
        .serve_connection(TokioIo::new(stream), TowerToHyperService::new(service));
    tokio::pin!(connection);
    // Errors are clients that went away; there is nobody to tell.
    tokio::select! {
        _ = connection.as_mut() => {}
        () = async { let _ = stopping.wait_for(|stop| *stop).await; } => {
            connection.as_mut().graceful_shutdown();
            let _ = connection.await;
        }
    }
}

/// The last address is the one the proxy itself saw; whatever stands before it, the client may
/// have made up.
fn forwarded_for(headers: &HeaderMap) -> Option<IpAddr> {
    let last = headers.get_all("x-forwarded-for").iter().next_back()?;
    last.to_str().ok()?.rsplit(',').next()?.trim().parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_proxys_own_entry_counts() {
        let mut headers = HeaderMap::new();
        assert_eq!(forwarded_for(&headers), None);
        headers.append("x-forwarded-for", "1.1.1.1".parse().unwrap());
        headers.append("x-forwarded-for", "2.2.2.2, 3.3.3.3".parse().unwrap());
        assert_eq!(forwarded_for(&headers), "3.3.3.3".parse().ok());
        headers.append("x-forwarded-for", "nonsense".parse().unwrap());
        assert_eq!(forwarded_for(&headers), None);
    }
}
