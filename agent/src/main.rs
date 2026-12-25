//! Hangar Backup agent: `install`, `uninstall`, `connect`, `run`, `--version`; see [`USAGE`].

use std::process::ExitCode;

use anyhow::{bail, Context as _, Result};
#[cfg(windows)]
use hangar_backup_agent::setup::texts::{self, fill};
use hangar_backup_agent::{
    ask_hidden, connect, default_dir, only_system_libraries, open_export, platform,
    run_in_foreground, setup, system, update_probe, write_template, ServiceError, Settings,
    Template, DIR_VARIABLE, UPDATE_PROBE_ARGUMENT,
};
#[cfg(windows)]
use hangar_backup_agent::{Access, AccessError};
#[cfg(windows)]
use hangar_backup_protocol::{Invite, InviteError};
use hangar_backup_protocol::{PROTOCOL_VERSION, VERSION};

const USAGE: &str = "usage:
  as a service that starts with the computer and backs up every user's files (administrator):
    hangar-backup-agent install [<invite>] [--name <name>] [--replace]
    hangar-backup-agent uninstall [--delete-data]
  by hand, for the files you may read yourself:
    hangar-backup-agent connect <invite> [--name <name>] [--replace]
    hangar-backup-agent run
  on the rescue stick, writes the image of a disk back (Linux, root):
    hangar-backup-agent rescue
  ready programs for before and after a backup (administrator):
    hangar-backup-agent hook-template <postgresql|mariadb|sqlite|docker>
  out of an export from the web interface, makes the ZIP again (asks for its password):
    hangar-backup-agent open-export <file> <folder>
  hangar-backup-agent --version";

fn main() -> ExitCode {
    only_system_libraries();
    // The rescue stick reads the exit code, so this one does not go through `start`.
    if std::env::args().skip(1).eq(["rescue".to_owned()]) {
        return ExitCode::from(hangar_backup_agent::rescue());
    }
    match start() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("hangar-backup-agent: {error:#}");
            ExitCode::FAILURE
        }
    }
}

fn start() -> Result<()> {
    let mut args = std::env::args().skip(1).collect::<Vec<_>>().into_iter();
    match args.next().as_deref() {
        Some("--help" | "-h") => {
            println!("{USAGE}\n\nWith `-` as the invite, it is read from the first line of stdin.");
            Ok(())
        }
        Some("--version") => {
            println!("hangar-backup-agent {VERSION} (protocol {PROTOCOL_VERSION})");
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
        // Only for the packages of the system (`tools/packages`).
        Some("install") if args.clone().eq([system::PACKAGE_ARGUMENT.to_owned()]) => {
            let done = runtime()?.block_on(system::install_package())?;
            println!("{}", packaged(&done));
            Ok(())
        }
        Some("install") => {
            let wanted = Wanted::parse(args)?;
            let installing = system::install(
                wanted.invite.as_deref(),
                wanted.name.as_deref(),
                wanted.replace,
                system::IconSource::BesideOrServer,
            );
            let layout = runtime()?.block_on(installing)?;
            println!("{}", installed(&layout));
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
        Some("hook-template") => {
            let template = args.next().and_then(|name| name.parse::<Template>().ok());
            let (Some(template), None) = (template, args.next()) else {
                bail!("{USAGE}");
            };
            hook_template(template)
        }
        Some("open-export") => {
            let (Some(file), Some(folder), None) = (args.next(), args.next(), args.next()) else {
                bail!("{USAGE}");
            };
            let ask = || ask_hidden("Password of the export: ");
            let zip = open_export(file.as_ref(), folder.as_ref(), ask)?;
            println!("Written: {}", zip.display());
            Ok(())
        }
        // Only for the agent that is about to be replaced.
        Some(UPDATE_PROBE_ARGUMENT) => {
            let (Some(version), Some(dir), None) = (args.next(), args.next(), args.next()) else {
                bail!("{USAGE}");
            };
            update_probe(&version, dir.as_ref()).map_err(anyhow::Error::msg)
        }
        // Only for the system.
        Some("service") if args.next().is_none() => Ok(system::serve()?),
        Some("run") if args.next().is_none() => match run_in_foreground(&settings()?) {
            Err(ServiceError::Api(error)) => Err(error.into()),
            other => other.map_err(Into::into),
        },
        // A double click on the program the server handed out with an invite.
        None => double_click(false),
        Some(setup::ELEVATED_ARGUMENT) if args.next().is_none() => double_click(true),
        _ => bail!("{USAGE}"),
    }
}

fn installed(layout: &system::Layout) -> String {
    format!(
        "Installed as {}. The agent runs now and starts with the computer.",
        layout.agent.display()
    )
}

fn packaged(done: &system::Packaged) -> String {
    let program = done.layout.agent.display();
    if done.removed {
        return format!(
            "Installed as {program}, but the server no longer knows this computer: it was removed \
             there, and nothing is backed up. Connect it again with a new invite from the web \
             interface (administrator):\n  \"{program}\" install <invite> --replace"
        );
    }
    let mut text = match done.connected {
        true => format!("Installed as {program}. The connection stays and the agent runs."),
        false => format!(
            "Installed as {program}. Connect this computer with an invite from the web interface \
             (administrator):\n  \"{program}\" install <invite>"
        ),
    };
    if done.kept_newer {
        text.push_str("\nThe installed agent is newer than this package and was kept.");
    }
    text
}

/// Without arguments: the invite behind the program installs it, on Windows. Where there is none,
/// or on another system, the usage is all there is.
#[cfg(not(windows))]
fn double_click(_elevated: bool) -> Result<()> {
    bail!("{USAGE}")
}

/// Whatever goes wrong in the window of an installer must stay readable: what happened, what to do
/// next, and a wait for Enter before the window closes.
#[cfg(windows)]
struct Failure {
    message: String,
    next: Option<&'static str>,
}

#[cfg(windows)]
impl Failure {
    fn new(message: impl Into<String>, next: Option<&'static str>) -> Self {
        Self {
            message: message.into(),
            next,
        }
    }
}

#[cfg(windows)]
impl From<system::SystemError> for Failure {
    fn from(error: system::SystemError) -> Self {
        let texts = texts::own();
        Self::new(setup::told(&error, texts), setup::next_step(&error, texts))
    }
}

#[cfg(windows)]
fn double_click(elevated: bool) -> Result<()> {
    let texts = texts::own();
    let invite = match system::own_invite() {
        Ok(Some(invite)) => invite,
        Ok(None) if !elevated => bail!("{USAGE}"),
        Ok(None) => return finish(Err(Failure::new(texts.no_invite, None))),
        Err(error) => {
            let message = format!("{} {error}", texts.failed);
            return finish(Err(Failure::new(message, Some(texts.double_click_again))));
        }
    };
    finish(installer(&invite, elevated))
}

/// `Ok(true)`: this process did the installation and its window is to wait.
#[cfg(windows)]
fn finish(result: Result<bool, Failure>) -> Result<()> {
    match result {
        Ok(wait) => {
            if wait {
                wait_for_enter();
            }
            Ok(())
        }
        Err(failure) => {
            eprintln!("{}", failure.message);
            if let Some(next) = failure.next {
                eprintln!("{next}");
            }
            wait_for_enter();
            // Told above already; the exit code tells the window that started this one.
            std::process::exit(1)
        }
    }
}

#[cfg(windows)]
fn wait_for_enter() {
    println!("{}", texts::own().press_enter);
    let _ = std::io::stdin().read_line(&mut String::new());
}

#[cfg(windows)]
fn ask(question: &str) -> String {
    use std::io::Write as _;
    print!("{question}");
    let _ = std::io::stdout().flush();
    let mut answer = String::new();
    let _ = std::io::stdin().read_line(&mut answer);
    answer
}

#[cfg(windows)]
fn installer(invite: &str, marked: bool) -> Result<bool, Failure> {
    let texts = texts::own();
    match setup::step(system::is_admin(), marked)? {
        setup::Step::Elevate => {
            println!("{}", texts.elevating);
            let ended = system::run_elevated(setup::ELEVATED_ARGUMENT).map_err(|error| {
                Failure::new(setup::told(&error, texts), Some(texts.double_click_again))
            })?;
            match ended {
                0 => Ok(false),
                code => Err(Failure::new(
                    fill(texts.failed_code, "code", &code.to_string()),
                    None,
                )),
            }
        }
        setup::Step::Install => install_here(invite).map(|()| true),
    }
}

/// The administrator confirms where this computer is going to be connected, as an installer from
/// somebody else's invite would connect it there as well.
#[cfg(windows)]
fn install_here(invite: &str) -> Result<(), Failure> {
    let texts = texts::own();
    let parsed: Invite = invite
        .parse()
        .map_err(|_: InviteError| Failure::new(texts.bad_invite, Some(texts.download_again)))?;
    println!("{}", fill(texts.connects_to, "address", &parsed.address));
    if let Some(fingerprint) = parsed.fingerprint {
        let fingerprint = fingerprint.to_string();
        println!("{}", fill(texts.fingerprint, "fingerprint", &fingerprint));
    }
    if !setup::confirmed(&ask(texts.question), texts) {
        return Err(Failure::new(texts.cancelled, None));
    }
    let failed = |error: String| Failure::new(format!("{} {error}", texts.failed), None);
    let layout = system::Layout::system()?;
    let (invite, replace) = match Access::load(&layout.data) {
        Ok(access) => {
            let question = fill(texts.connected, "address", &access.address);
            match setup::existing(&ask(&question)) {
                setup::Existing::Replace => (Some(invite), true),
                setup::Existing::Keep => (None, false),
            }
        }
        Err(AccessError::Missing) => (Some(invite), false),
        Err(error) => return Err(failed(error.to_string())),
    };
    let installing = system::install(invite, None, replace, system::IconSource::Server);
    let layout = runtime()
        .map_err(|error| failed(error.to_string()))?
        .block_on(installing)?;
    let program = layout.agent.display().to_string();
    println!("{}", fill(texts.installed, "path", &program));
    Ok(())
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

/// Into the folder of the installed service, or of the agent run by hand that
/// the variable names.
fn hook_template(template: Template) -> Result<()> {
    system::check_admin()?;
    let dir = match std::env::var_os(DIR_VARIABLE) {
        Some(_) => settings()?.dir,
        None => system::Layout::system()?.data,
    };
    let written = write_template(&dir, template)?;
    println!(
        "Written:\n  {}\n  {}",
        written.before.display(),
        written.after.display()
    );
    println!("Read the first one, fill in what it asks for, and name both in the job.");
    if let Some(export) = written.export {
        println!("The job has to back up this folder: {}", export.display());
    }
    Ok(())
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
    fn a_package_on_a_removed_device_does_not_call_it_a_success() {
        let done = |removed| system::Packaged {
            layout: system::Layout::system().unwrap(),
            connected: true,
            kept_newer: false,
            removed,
        };
        assert!(packaged(&done(false)).contains("the agent runs"));
        let text = packaged(&done(true));
        assert!(!text.contains("the agent runs"), "{text}");
        assert!(
            text.contains("removed") && text.contains("--replace"),
            "{text}"
        );
    }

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
