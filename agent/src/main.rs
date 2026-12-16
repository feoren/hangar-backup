//! Hangar Backup agent: `install`, `uninstall`, `connect`, `run`, `--version`; see [`USAGE`].

use std::process::ExitCode;

use anyhow::{bail, Context as _, Result};
use hangar_backup_agent::{
    connect, default_dir, only_system_libraries, platform, run_in_foreground, system, ServiceError,
    Settings, DIR_VARIABLE,
};
use hangar_backup_protocol::PROTOCOL_VERSION;

const USAGE: &str = "usage:
  as a service that starts with the computer and backs up every user's files (administrator):
    hangar-backup-agent install [<invite>] [--name <name>] [--replace]
    hangar-backup-agent uninstall [--delete-data]
  by hand, for the files you may read yourself:
    hangar-backup-agent connect <invite> [--name <name>] [--replace]
    hangar-backup-agent run
  hangar-backup-agent --version";

fn main() -> ExitCode {
    only_system_libraries();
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
            let wanted = Wanted::parse(args)?;
            let invite = wanted
                .invite
                .with_context(|| format!("the invite is missing\n{USAGE}"))?;
            let settings = settings()?;
            let connecting = connect(&settings, &invite, wanted.name.as_deref(), wanted.replace);
            let connected = runtime()?.block_on(connecting)?;
            println!(
                "Connected to {} as device {}. Start the agent with: hangar-backup-agent run",
                connected.address, connected.device_id
            );
            Ok(())
        }
        Some("install") => {
            let wanted = Wanted::parse(args)?;
            let installing = system::install(
                wanted.invite.as_deref(),
                wanted.name.as_deref(),
                wanted.replace,
            );
            let layout = runtime()?.block_on(installing)?;
            println!(
                "Installed as {}. The agent runs now and starts with the computer.",
                layout.agent.display()
            );
            Ok(())
        }
        Some("uninstall") => {
            let with_data = match (args.next().as_deref(), args.next()) {
                (None, _) => false,
                (Some("--delete-data"), None) => true,
                _ => bail!("unexpected argument\n{USAGE}"),
            };
            let left = system::uninstall(with_data)?;
            println!("The service is removed. The backups stay on the server.");
            for path in left {
                println!("Still in use, delete it later: {}", path.display());
            }
            if !with_data {
                println!(
                    "Its connection stays too, for another installation; --delete-data removes it."
                );
            }
            Ok(())
        }
        // Only for the system.
        Some("service") if args.next().is_none() => Ok(system::serve()?),
        Some("run") if args.next().is_none() => match run_in_foreground(&settings()?) {
            Err(ServiceError::Api(error)) => Err(error.into()),
            other => other.map_err(Into::into),
        },
        _ => bail!("{USAGE}"),
    }
}

/// What `connect` and `install` take.
#[derive(Default)]
struct Wanted {
    invite: Option<String>,
    name: Option<String>,
    replace: bool,
}

impl Wanted {
    fn parse(mut args: impl Iterator<Item = String>) -> Result<Self> {
        let mut wanted = Self::default();
        while let Some(arg) = args.next() {
            match arg.as_str() {
                "--name" => wanted.name = Some(args.next().context("--name needs a value")?),
                "--replace" => wanted.replace = true,
                _ if wanted.invite.is_none() && (arg == "-" || !arg.starts_with('-')) => {
                    wanted.invite = Some(arg);
                }
                _ => bail!("unexpected argument\n{USAGE}"),
            }
        }
        if let Some(invite) = wanted.invite.as_mut().filter(|invite| *invite == "-") {
            invite.clear();
            std::io::stdin()
                .read_line(invite)
                .context("the invite cannot be read from stdin")?;
        }
        Ok(wanted)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_option_nobody_knows_is_no_invite() {
        let parse = |args: &[&str]| Wanted::parse(args.iter().map(|arg| (*arg).to_owned()));
        let wanted = parse(&["invite", "--replace", "--name", "-x"]).unwrap();
        assert_eq!(wanted.invite.as_deref(), Some("invite"));
        assert_eq!(wanted.name.as_deref(), Some("-x"));
        assert!(wanted.replace);
        assert!(parse(&[]).unwrap().invite.is_none());
        for args in [&["-h"][..], &["--force"], &["one", "two"], &["--name"]] {
            assert!(parse(args).is_err(), "{args:?}");
        }
    }
}
