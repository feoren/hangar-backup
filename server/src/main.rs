use std::io::{Read as _, Write as _};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::path::PathBuf;
use std::time::Duration;

use anyhow::{bail, Context as _};
use hangar_backup_server::store::Store;
use hangar_backup_server::{http, VERSION};

const DEFAULT_PORT: u16 = 8080;

fn main() -> anyhow::Result<()> {
    match std::env::args().nth(1).as_deref() {
        None | Some("serve") => serve(),
        Some("healthcheck") => healthcheck(),
        Some("--version") => {
            println!("hangar-backup-server {VERSION}");
            Ok(())
        }
        Some(other) => bail!("unknown command `{other}`; use serve, healthcheck or --version"),
    }
}

fn port() -> anyhow::Result<u16> {
    match std::env::var("HANGAR_BACKUP_PORT") {
        Ok(text) => text.parse().context("HANGAR_BACKUP_PORT is not a port"),
        Err(_) => Ok(DEFAULT_PORT),
    }
}

/// The image sets both folders; without it they lie in the working folder.
fn folder(variable: &str, default: &str) -> PathBuf {
    std::env::var_os(variable)
        .filter(|value| !value.is_empty())
        .map_or_else(|| default.into(), PathBuf::from)
}

#[tokio::main]
async fn serve() -> anyhow::Result<()> {
    // Loopback unless told otherwise; the image sets 0.0.0.0 and the port mapping decides.
    let bind = match std::env::var("HANGAR_BACKUP_BIND") {
        Ok(text) => text
            .parse()
            .context("HANGAR_BACKUP_BIND is not an address")?,
        Err(_) => Ipv4Addr::LOCALHOST.into(),
    };
    let address = SocketAddr::new(bind, port()?);
    let store = Store::open(
        &folder("HANGAR_BACKUP_DATA", "data"),
        &folder("HANGAR_BACKUP_CONFIG", "config"),
    )
    .await
    .context("cannot open the backups")?;
    let listener = tokio::net::TcpListener::bind(address)
        .await
        .with_context(|| format!("cannot listen on {address}"))?;
    println!("hangar-backup-server {VERSION} listens on http://{address}");
    axum::serve(listener, http::router())
        .with_graceful_shutdown(stop_signal())
        .await?;
    store.close().await;
    Ok(())
}

async fn stop_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
        // Without the handler `docker stop` still ends the server, only less gently.
        if let Ok(mut terminate) = signal(SignalKind::terminate()) {
            tokio::select! {
                _ = terminate.recv() => {}
                _ = tokio::signal::ctrl_c() => {}
            }
            return;
        }
    }
    let _ = tokio::signal::ctrl_c().await;
}

/// For the container's HEALTHCHECK: the image has no shell and no curl.
fn healthcheck() -> anyhow::Result<()> {
    let address = SocketAddr::from((Ipv4Addr::LOCALHOST, port()?));
    let wait = Duration::from_secs(3);
    let mut stream = TcpStream::connect_timeout(&address, wait)?;
    stream.set_read_timeout(Some(wait))?;
    stream.write_all(
        b"GET /api/v1/health HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
    )?;
    let mut start = [0u8; 12];
    stream.read_exact(&mut start)?;
    if &start != b"HTTP/1.1 200" {
        bail!("the server does not answer its health check");
    }
    Ok(())
}
