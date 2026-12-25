use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{bail, Context as _};
use hangar_backup_server::admin::Admin;
use hangar_backup_server::app::App;
use hangar_backup_server::config::Config;
use hangar_backup_server::copy::SecondCopy;
use hangar_backup_server::store::{Store, BALLAST_BYTES};
use hangar_backup_server::tls::Identity;
use hangar_backup_server::{serve, VERSION};
use rustls::pki_types::ServerName;

const USAGE: &str =
    "use serve, healthcheck, reset-password, rebuild-database, discard-manifest or --version";

fn main() -> anyhow::Result<()> {
    match std::env::args().nth(1).as_deref() {
        None | Some("serve") => run(),
        Some("healthcheck") => healthcheck(),
        Some("reset-password") => reset_password(),
        Some("rebuild-database") => rebuild_database(),
        Some("discard-manifest") => discard_manifest(),
        Some("--version") => {
            println!("hangar-backup-server {VERSION}");
            Ok(())
        }
        Some(other) => bail!("unknown command `{other}`; {USAGE}"),
    }
}

async fn open_store(config: &Config) -> anyhow::Result<Store> {
    Store::open(&config.data, &config.config)
        .await
        .context("cannot open the backups")
}

#[tokio::main]
async fn run() -> anyhow::Result<()> {
    let config = Config::from_env()?;
    let heartbeat = Config::heartbeat()?;
    let mut store = open_store(&config).await?;
    store.set_ballast(BALLAST_BYTES);
    store.keep_ballast().await;
    let copy = config.copy_folder()?;
    let identity = match config.tls {
        true => Some(Identity::load_or_make(&config.config)?),
        false => None,
    };
    let fingerprint = identity.as_ref().map(Identity::fingerprint);
    let tls = identity.as_ref().map(Identity::server_config).transpose()?;
    let listener = tokio::net::TcpListener::bind(config.address)
        .await
        .with_context(|| format!("cannot listen on {}", config.address))?;
    let mut app = App::new(store, &config, identity.as_ref()).await?;
    app.copy = SecondCopy::new(&app.store, copy);
    app.heartbeat = heartbeat;
    let app = Arc::new(app);
    let scheme = if config.tls { "https" } else { "http" };
    println!(
        "hangar-backup-server {VERSION} listens on {scheme}://{}",
        config.address
    );
    match fingerprint {
        Some(fingerprint) => println!(
            "certificate fingerprint (SHA-256): {fingerprint}\n\
             compare it with the one your browser shows before you enter a code or password"
        ),
        None => println!(
            "without encryption of its own: only the reverse proxy may reach this port, and it \
             must append the client's address to X-Forwarded-For"
        ),
    }
    if let Some(heartbeat) = &app.heartbeat {
        println!(
            "a heartbeat goes to the monitoring service every {} seconds while the store works, the \
             first one in {} seconds",
            heartbeat.every.as_secs(),
            heartbeat.rest.as_secs()
        );
    }
    if config.trusts_the_whole_network() {
        eprintln!(
            "warning: HANGAR_BACKUP_TRUSTED_PROXIES is left at all private networks, so every \
             device there counts as a proxy and can name any address in X-Forwarded-For, which \
             gets around the limits on sign-in attempts; set it to the address of the reverse \
             proxy"
        );
    }
    if let Some(code) = app.admin.setup_code() {
        println!(
            "this server is not set up yet; open the web interface and enter this setup code: {}",
            code.as_str()
        );
    }
    serve::serve(app.clone(), listener, tls, stop_signal()).await;
    // Still shared only when a request outlived the deadline; the database can bear that.
    if let Ok(app) = Arc::try_unwrap(app).map_err(|_| ()) {
        app.store.close().await;
    }
    Ok(())
}

/// For an admin who lost the password. Needs the server to be stopped.
#[tokio::main]
async fn reset_password() -> anyhow::Result<()> {
    let store = open_store(&Config::from_env()?).await?;
    Admin::open(&store).await?.forget_password().await?;
    store.close().await;
    println!("the password is gone, and the second factor and the passkeys with it; the next start shows a new setup code");
    Ok(())
}

/// For an admin whose database is lost while the backups are still there.
#[tokio::main]
async fn rebuild_database() -> anyhow::Result<()> {
    let config = Config::from_env()?;
    let rebuilt = Store::rebuild(&config.data, &config.config)
        .await
        .context("the database was not made anew")?;
    println!(
        "the database is back with {} backups; the next start shows a new setup code",
        rebuilt.snapshots
    );
    println!("these computers may connect again; remove those that should not:");
    for name in &rebuilt.devices {
        println!("  {name}");
    }
    match rebuilt.lock_days {
        Some(days) => println!("backups stay locked for {days} days"),
        None => println!("the lock period is off; turn it on again if you had one"),
    }
    println!("old backups stay until you have looked at what each job keeps");
    for id in &rebuilt.lost {
        println!(
            "warning: the manifest of backup {id} cannot be used, so it is not in the list; \
             no space comes back until you give it up with `discard-manifest {id}`"
        );
    }
    for id in &rebuilt.damaged {
        println!("warning: a part of the file list of backup {id} is damaged");
    }
    Ok(())
}

/// For an admin whose server deletes nothing any more because of one manifest.
#[tokio::main]
async fn discard_manifest() -> anyhow::Result<()> {
    let id = std::env::args().nth(2).and_then(|id| id.parse().ok());
    let id = id.context("name the number of the backup: discard-manifest <number>")?;
    let store = open_store(&Config::from_env()?).await?;
    let discarded = store.discard_manifest(id).await;
    store.close().await;
    discarded?;
    println!("backup {id} is given up; the server deletes what only that one needs");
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
    let config = Config::from_env()?;
    let address = SocketAddr::from((Ipv4Addr::LOCALHOST, config.address.port()));
    let wait = Duration::from_secs(3);
    let mut stream = TcpStream::connect_timeout(&address, wait)?;
    stream.set_read_timeout(Some(wait))?;
    if !config.tls {
        return ask_for_health(stream);
    }
    let own = Identity::load(&config.config)?.context("the server has no certificate yet")?;
    let client = hangar_backup_tls::client_config(own.fingerprint())?;
    let name = ServerName::try_from("localhost")?;
    let mut connection = rustls::ClientConnection::new(Arc::new(client), name)?;
    ask_for_health(rustls::Stream::new(&mut connection, &mut stream))
}

fn ask_for_health(mut stream: impl Read + Write) -> anyhow::Result<()> {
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
