//! Hangar Backup agent: `connect <invite> [--name <name>] [--replace]`, `run`, `--version`.

use std::process::ExitCode;

use anyhow::{bail, Context as _, Result};
use hangar_backup_agent::{
    connect, default_dir, platform, run, ServiceError, Settings, DIR_VARIABLE,
};
use hangar_backup_protocol::PROTOCOL_VERSION;

const USAGE: &str = "usage: hangar-backup-agent connect <invite> [--name <name>] [--replace]\n       hangar-backup-agent run\n       hangar-backup-agent --version";

fn main() -> ExitCode {
    match start() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("hangar-backup-agent: {error:#}");
            ExitCode::FAILURE
        }
    }
}

fn start() -> Result<()> {
    let mut args = std::env::args().skip(1);
    match args.next().as_deref() {
        Some("--help" | "-h") => {
            println!("{USAGE}\n\nWith `-` as the invite, it is read from the first line of stdin.");
            Ok(())
        }
        Some("--version") => {
            println!(
                "hangar-backup-agent {} (protocol {PROTOCOL_VERSION})",
                env!("CARGO_PKG_VERSION")
            );
            Ok(())
        }
        Some("connect") => {
            let (mut invite, mut name, mut replace) = (None, None, false);
            while let Some(arg) = args.next() {
                match arg.as_str() {
                    "--name" => name = Some(args.next().context("--name needs a value")?),
                    "--replace" => replace = true,
                    _ if invite.is_none() && !arg.starts_with("--") => invite = Some(arg),
                    _ => bail!("unexpected argument\n{USAGE}"),
                }
            }
            let mut invite = invite.with_context(|| format!("the invite is missing\n{USAGE}"))?;
            if invite == "-" {
                invite.clear();
                std::io::stdin()
                    .read_line(&mut invite)
                    .context("the invite cannot be read from stdin")?;
            }
            let settings = settings()?;
            let connected =
                runtime()?.block_on(connect(&settings, &invite, name.as_deref(), replace))?;
            println!(
                "Connected to {} as device {}. Start the agent with: hangar-backup-agent run",
                connected.address, connected.device_id
            );
            Ok(())
        }
        Some("run") if args.next().is_none() => {
            let settings = settings()?;
            let runtime = runtime()?;
            let result = runtime.block_on(run(&settings, shutdown_signal()));
            // A thread stuck in a read of a dead drive must not keep the agent from ending.
            runtime.shutdown_timeout(std::time::Duration::from_secs(5));
            match result {
                Err(ServiceError::Api(error)) => Err(error.into()),
                other => other.map_err(Into::into),
            }
        }
        _ => bail!("{USAGE}"),
    }
}

fn settings() -> Result<Settings> {
    let dir = default_dir(platform(), &|name| std::env::var_os(name))
        .with_context(|| format!("no folder for the agent's data; set {DIR_VARIABLE}"))?;
    Ok(Settings::new(dir))
}

fn runtime() -> Result<tokio::runtime::Runtime> {
    Ok(tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?)
}

/// Ctrl+C everywhere, SIGTERM where there is one.
async fn shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
        if let Ok(mut term) = signal(SignalKind::terminate()) {
            tokio::select! {
                _ = tokio::signal::ctrl_c() => {}
                _ = term.recv() => {}
            }
            return;
        }
    }
    let _ = tokio::signal::ctrl_c().await;
}
