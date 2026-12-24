//! The agent replaces itself (`Action::UpdateAgent`): only with a program that the key of the
//! releases signed, and with the program before kept beside it until the new one has reached the
//! server.
//!
//! The order of the checks: the signature file (small), its form, the signature, the name (this
//! system), the version (the one asked for and newer), then the program with exactly the signed
//! size and hash. Only then is it written, into the folder of the program, which only the system
//! and the administrators can change, so nothing can be swapped between a check and a start.
//!
//! The change itself leaves a program in its place at every moment: the old one gets a second
//! name, then the new one is renamed over the first. `update.json` in the agent's folder says how
//! far it got; [`on_start`] reads it before anything else is done.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use aws_lc_rs::{digest, signature};
use hangar_backup_protocol::agent::CommandResult;
use hangar_backup_protocol::ease::SignedProgram;
use hangar_backup_protocol::{reason, Target, VERSION};
use serde::{Deserialize, Serialize};

use crate::access::{folder_weakness, write_secret};
use crate::api::Api;
use crate::shared::Said;
use crate::system::{replace_program, save_program, Layout};
use crate::{log, Settings};

/// The keys of the releases, as `build.rs` read it.
const BUILT_KEYS: Option<&str> = option_env!("HANGAR_BACKUP_UPDATE_KEY_CHECKED");
/// A signature file is a few hundred bytes.
const MAX_SIGNATURE_FILE: usize = 4096;
/// What stands behind the name of the program for the next one and the one before.
pub const NEW: &str = "new";
pub const OLD: &str = "old";
const STATE: &str = "update.json";
/// Starts of a new program that did not reach the server before the old one comes back.
const MAX_STARTS: u32 = 3;
/// How long a new program has to reach the server.
pub const CONFIRM_WITHIN: Duration = Duration::from_secs(10 * 60);
/// How long the new program has for the test before it takes a place.
const PROBE_LIMIT: Duration = Duration::from_secs(90);
/// The argument of that test.
pub const PROBE_ARGUMENT: &str = "update-probe";

pub type Key = [u8; 32];

/// The keys whose signature counts, the spare ones too; none when the agent was built without.
pub fn built_keys() -> Vec<Key> {
    read_keys(BUILT_KEYS.unwrap_or_default())
}

fn read_keys(text: &str) -> Vec<Key> {
    let read = |text: &str| {
        let mut key = [0; 32];
        for (byte, pair) in key.iter_mut().zip(text.as_bytes().chunks(2)) {
            *byte = u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok()?;
        }
        (text.len() == 64).then_some(key)
    };
    text.split(',').filter_map(read).collect()
}

/// Where an installation that can replace itself has its things.
#[derive(Debug, Clone)]
pub struct Release {
    pub keys: Vec<Key>,
    pub target: Target,
    /// The program of the service.
    pub program: PathBuf,
    pub tray: Option<PathBuf>,
    /// The agent's folder.
    pub data: PathBuf,
}

impl Release {
    /// Only the installed service, built with a key, in a folder nobody else can change: a
    /// program run by hand has nothing that would start the new one.
    pub fn of_installation(settings: &Settings) -> Option<Self> {
        let keys = built_keys();
        if keys.is_empty() {
            return None;
        }
        let layout = Layout::system().ok()?;
        let real = |path: &Path| path.canonicalize().ok();
        let own = real(&std::env::current_exe().ok()?)?;
        if real(&layout.agent)? != own || settings.dir != layout.data {
            return None;
        }
        if folder_weakness(layout.agent.parent()?).ok()?.is_some() {
            log("others can change the folder of the program; it does not replace itself".into());
            return None;
        }
        Some(Self {
            keys,
            target: Target::this()?,
            program: layout.agent,
            tray: layout.tray,
            data: layout.data,
        })
    }
}

/// Why a program is not taken.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Refused {
    /// It does not carry what the release key says about it.
    #[error("the new program is not signed for this: {0}")]
    Unsigned(&'static str),
    #[error("the new program could not be put in place: {0}")]
    Failed(String),
}

impl Refused {
    pub fn result(&self) -> CommandResult {
        let (code, detail) = match self {
            Self::Unsigned(why) => (reason::UPDATE_UNSIGNED, (*why).to_owned()),
            Self::Failed(why) => (reason::UPDATE_FAILED, why.clone()),
        };
        Said::about(code, detail, self.to_string()).failed()
    }
}

fn failed(error: impl std::fmt::Display) -> Refused {
    Refused::Failed(error.to_string())
}

/// `X.Y.Z` as numbers; `None` for anything else.
pub(crate) fn numbers(version: &str) -> Option<[u32; 3]> {
    let mut parts = version.split('.').map(|part| {
        let digits = !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit());
        digits.then(|| part.parse().ok()).flatten()
    });
    let found = [parts.next()??, parts.next()??, parts.next()??];
    parts.next().is_none().then_some(found)
}

/// The `X.Y.Z` of a version that may name its build, `X.Y.Z-Build`.
pub fn base(version: &str) -> &str {
    version.split_once('-').map_or(version, |(base, _)| base)
}

/// What the signature file says, if it says it about `file` in the version `wanted`.
fn signed(text: &[u8], keys: &[Key], file: &str, wanted: &str) -> Result<SignedProgram, Refused> {
    let program: SignedProgram = serde_json::from_slice(text)
        .map_err(|_| Refused::Unsigned("the signature file cannot be read"))?;
    if !program.is_well_formed() {
        return Err(Refused::Unsigned("the signature file cannot be read"));
    }
    let mut bytes = [0; 64];
    for (byte, pair) in bytes.iter_mut().zip(program.signature.as_bytes().chunks(2)) {
        *byte = std::str::from_utf8(pair)
            .ok()
            .and_then(|pair| u8::from_str_radix(pair, 16).ok())
            .ok_or(Refused::Unsigned("the signature file cannot be read"))?;
    }
    let message = program.message();
    let is_of = |key: &Key| {
        let key = signature::UnparsedPublicKey::new(&signature::ED25519, key);
        key.verify(&message, &bytes).is_ok()
    };
    if !keys.iter().any(is_of) {
        return Err(Refused::Unsigned("the signature is not of the release key"));
    }
    if program.name != file {
        return Err(Refused::Unsigned("it is signed for another program"));
    }
    if program.version != wanted {
        return Err(Refused::Unsigned("it is signed for another version"));
    }
    Ok(program)
}

/// Never the same or an older version than the one that runs.
fn newer(wanted: &str, current: &str) -> Result<(), Refused> {
    match (numbers(wanted), numbers(base(current))) {
        (Some(wanted), Some(current)) if wanted > current => Ok(()),
        _ => Err(Refused::Failed(format!(
            "version {} is not newer than {}",
            wanted.escape_default(),
            base(current)
        ))),
    }
}

fn check_content(content: &[u8], program: &SignedProgram) -> Result<(), Refused> {
    if u64::try_from(content.len()).ok() != Some(program.size) {
        return Err(Refused::Unsigned("its size is not the signed one"));
    }
    let hash = digest::digest(&digest::SHA256, content);
    let hex: String = hash.as_ref().iter().map(|b| format!("{b:02x}")).collect();
    match hex == program.sha256 {
        true => Ok(()),
        false => Err(Refused::Unsigned("its content is not the signed one")),
    }
}

/// The program `file` of version `wanted` from the server, checked in every part.
pub async fn fetch(api: &Api, keys: &[Key], file: &str, wanted: &str) -> Result<Vec<u8>, Refused> {
    let text = api
        .download(&format!("{file}.sig"), MAX_SIGNATURE_FILE)
        .await
        .map_err(|error| Refused::Failed(format!("the signature was not fetched: {error}")))?;
    let program = signed(&text, keys, file, wanted)?;
    let size = usize::try_from(program.size).map_err(failed)?;
    let content = api
        .download(file, size)
        .await
        .map_err(|error| Refused::Failed(format!("the program was not fetched: {error}")))?;
    check_content(&content, &program)?;
    Ok(content.into())
}

/// The agent of a newer version, checked.
pub async fn fetch_agent(api: &Api, release: &Release, wanted: &str) -> Result<Vec<u8>, Refused> {
    newer(wanted, VERSION)?;
    fetch(api, &release.keys, &release.target.agent_file(), wanted).await
}

/// Where a change stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Phase {
    /// The new program has its place and has not yet reached the server.
    Trial,
    TakenBack,
    /// The change never happened.
    Failed,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Record {
    command: i64,
    /// Of the new program.
    version: String,
    phase: Phase,
    starts: u32,
}

fn load(data: &Path) -> Option<Record> {
    serde_json::from_slice(&fs::read(data.join(STATE)).ok()?).ok()
}

/// Complete or as it was before.
fn save(data: &Path, record: &Record) -> io::Result<()> {
    let path = data.join(STATE);
    let temporary = path.with_added_extension("tmp");
    let _ = fs::remove_file(&temporary);
    write_secret(&temporary, &serde_json::to_vec(record)?)?;
    fs::rename(&temporary, &path)?;
    sync_folder(data);
    Ok(())
}

pub fn forget(data: &Path) {
    let _ = fs::remove_file(data.join(STATE));
}

fn sync_folder(folder: &Path) {
    // Windows journals names by itself and opens no folder this way.
    #[cfg(unix)]
    if let Ok(folder) = fs::File::open(folder) {
        let _ = folder.sync_all();
    }
    #[cfg(not(unix))]
    let _ = folder;
}

pub fn beside(program: &Path, extension: &str) -> PathBuf {
    program.with_added_extension(extension)
}

/// Gives `from` the second name `to`, so the file stays whatever takes its first one.
fn second_name(from: &Path, to: &Path) -> io::Result<()> {
    match fs::remove_file(to) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    fs::hard_link(from, to)
}

/// The moments between which the change can break off, for the tests.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Written,
    Tested,
    Noted,
    Kept,
    Placed,
}

/// Puts `content` in the place of the program, which stays beside it. `test` tries the new one
/// before it gets the place; `cut` is asked after each step. On failure nothing has changed.
pub fn swap(
    release: &Release,
    command: i64,
    version: &str,
    content: &[u8],
    test: impl FnOnce(&Path) -> Result<(), String>,
    mut cut: impl FnMut(Step) -> io::Result<()>,
) -> Result<(), Refused> {
    let program = &release.program;
    let new = beside(program, NEW);
    let change = || -> Result<(), Refused> {
        save_program(content, &new).map_err(failed)?;
        cut(Step::Written).map_err(failed)?;
        test(&new).map_err(Refused::Failed)?;
        cut(Step::Tested).map_err(failed)?;
        let record = Record {
            command,
            version: version.to_owned(),
            phase: Phase::Trial,
            starts: 0,
        };
        save(&release.data, &record).map_err(failed)?;
        cut(Step::Noted).map_err(failed)?;
        second_name(program, &beside(program, OLD)).map_err(failed)?;
        cut(Step::Kept).map_err(failed)?;
        fs::rename(&new, program).map_err(failed)?;
        cut(Step::Placed).map_err(failed)
    };
    let changed = change();
    if changed.is_err() {
        forget(&release.data);
        let _ = fs::remove_file(&new);
    } else if let Some(folder) = program.parent() {
        sync_folder(folder);
    }
    changed
}

/// Runs the new program as `update-probe`: it has to start, be the version asked for and reach
/// the server with this agent's access. Blocks.
pub fn probe(program: &Path, version: &str, data: &Path) -> Result<(), String> {
    let mut command = std::process::Command::new(program);
    command
        .arg(PROBE_ARGUMENT)
        .arg(version)
        .arg(data)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null());
    let mut child = start(&mut command).map_err(|error| format!("it does not start: {error}"))?;
    let begun = std::time::Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => return Ok(()),
            Ok(Some(status)) => return Err(format!("its test failed: {status}")),
            Ok(None) if begun.elapsed() < PROBE_LIMIT => {
                std::thread::sleep(Duration::from_millis(200));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("its test did not end".into());
            }
        }
    }
}

/// Linux refuses to run a file just written while another thread starts a process of its own,
/// which holds it open for a moment.
fn start(command: &mut std::process::Command) -> io::Result<std::process::Child> {
    let mut tries = 0;
    loop {
        match command.spawn() {
            Err(error) if error.kind() == io::ErrorKind::ExecutableFileBusy && tries < 50 => {
                tries += 1;
                std::thread::sleep(Duration::from_millis(20));
            }
            spawned => return spawned,
        }
    }
}

/// What a starting agent has to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Start {
    Go,
    /// The program before has its place again: end now, so the system starts it.
    Restart,
}

/// The first thing an agent does, so a new program that fails later is counted.
pub fn on_start(data: &Path, program: &Path, own: &str) -> Start {
    let Some(mut record) = load(data) else {
        return Start::Go;
    };
    let new_one = base(own) == record.version;
    let noted = match record.phase {
        Phase::Trial if new_one && record.starts < MAX_STARTS => {
            record.starts += 1;
            save(data, &record)
        }
        Phase::Trial | Phase::TakenBack if new_one => return take_back(data, program),
        // It was noted and never took its place.
        Phase::Trial => {
            record.phase = Phase::Failed;
            save(data, &record)
        }
        Phase::TakenBack | Phase::Failed => return Start::Go,
    };
    if let Err(error) = noted {
        log(format!("the state of the update cannot be noted: {error}"));
    }
    Start::Go
}

/// Gives the program before its place again. Without it the new one stays.
pub fn take_back(data: &Path, program: &Path) -> Start {
    let Some(mut record) = load(data) else {
        return Start::Go;
    };
    let (old, new) = (beside(program, OLD), beside(program, NEW));
    if !old.is_file() {
        log("the program before is gone; the new one stays".into());
        forget(data);
        return Start::Go;
    }
    record.phase = Phase::TakenBack;
    // Noted first: a power cut after this finishes the change back at the next start.
    let back = save(data, &record)
        .and_then(|()| second_name(program, &new))
        .and_then(|()| fs::rename(&old, program));
    match back {
        Ok(()) => {
            if let Some(folder) = program.parent() {
                sync_folder(folder);
            }
            log("the new program did not reach the server; the one before is back".into());
            Start::Restart
        }
        Err(error) => {
            log(format!("the program before cannot be put back: {error}"));
            Start::Go
        }
    }
}

/// Whether a new program still has to reach the server.
pub fn on_trial(data: &Path, own: &str) -> bool {
    load(data).is_some_and(|record| record.phase == Phase::Trial && record.version == base(own))
}

/// The server has answered the new program: it stays. Whether there was a change to confirm.
pub fn confirm(data: &Path, program: &Path, own: &str) -> bool {
    if !on_trial(data, own) {
        return false;
    }
    forget(data);
    for left in ["old", "new"] {
        let _ = fs::remove_file(beside(program, left));
    }
    true
}

/// The answer to an order that comes again: after a restart, or because its answer got lost.
pub fn answer(data: &Path, command: i64, version: &str, own: &str) -> Option<CommandResult> {
    if version == base(own) {
        return Some(CommandResult::Done);
    }
    let record = load(data).filter(|record| record.command == command)?;
    let (code, message) = match record.phase {
        Phase::TakenBack => (
            reason::UPDATE_TAKEN_BACK,
            "The new agent did not start or did not reach the server; the one before is back.",
        ),
        Phase::Trial | Phase::Failed => (
            reason::UPDATE_FAILED,
            "The new agent did not take the place of the one before.",
        ),
    };
    Some(Said::new(code, message).failed())
}

/// The server has the answer.
pub fn answered(data: &Path, command: i64) {
    if load(data).is_some_and(|record| record.command == command && record.phase != Phase::Trial) {
        forget(data);
    }
}

/// The icon comes along, signed like the agent and of its version. Without it the new agent stays.
pub async fn update_tray(api: &Api, release: &Release, own: &str) {
    let (Some(to), Some(file)) = (&release.tray, release.target.tray_file()) else {
        return;
    };
    if !to.is_file() {
        return;
    }
    let done = async {
        let content = fetch(api, &release.keys, &file, base(own)).await?;
        replace_program(&content, to).map_err(failed)
    };
    if let Err(error) = done.await {
        log(format!("the icon stays as it is: {error}"));
    }
}

#[cfg(test)]
mod tests;
