//! A small stand-in for the Hangar Backup server: speaks the agent's routes with the wire types,
//! keeps what it receives and can be told to misbehave.
#![allow(dead_code)]

pub mod real;

use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use bytes::Bytes;
use hangar_backup_agent::{Settings, Timing};
use hangar_backup_protocol::agent::DevicePause;
use hangar_backup_protocol::agent::*;
use hangar_backup_protocol::ease::{Pause, PausedBy};
use hangar_backup_protocol::image::ImagePage;
use hangar_backup_protocol::proof::{
    FileProof, FileToProve, Nonce, ProofAnswer, ProofRequest, ProofState, Prover, ReadTicket,
    Taken, READ_TICKETS_HEADER,
};
use hangar_backup_protocol::{
    BackupKind, ChunkId, Entry, EntryKind, Job, JobSettings, Retention, PROTOCOL_HEADER,
};
use http_body_util::{BodyExt as _, Full};
use hyper::body::Incoming;
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{Method, Request, Response};
use hyper_util::rt::TokioIo;
use serde::de::DeserializeOwned;
use serde::Serialize;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpListener;
use tokio::task::JoinHandle;

pub const TOKEN: &str = "tok-test";
pub const SEED: u64 = 42;

/// Only the system, the administrators and this user may change what is made in the folder from now
/// on. Windows hands the rules of a folder on, and below the test folders everybody may write.
#[cfg(windows)]
pub fn close_to_others(folder: &Path) {
    // By their numbers: the names of these groups depend on the language of the system.
    let user = format!(
        "{}\\{}",
        std::env::var("USERDOMAIN").unwrap(),
        std::env::var("USERNAME").unwrap()
    );
    let closed = std::process::Command::new("icacls")
        .arg(folder)
        .args(["/inheritance:r", "/grant:r"])
        .args(["*S-1-5-18:(OI)(CI)F", "*S-1-5-32-544:(OI)(CI)F"])
        .arg(format!("{user}:(OI)(CI)F"))
        .output()
        .unwrap();
    assert!(closed.status.success());
}

/// Every signed-in user may change what is made in the folder from now on, whatever the folders
/// above hand on: a test must not depend on where the project lies.
#[cfg(windows)]
pub fn open_to_others(folder: &Path) {
    let opened = std::process::Command::new("icacls")
        .arg(folder)
        .args(["/grant", "*S-1-5-11:(OI)(CI)M"])
        .output()
        .unwrap();
    assert!(opened.status.success());
}

pub struct TempDir(PathBuf);

impl TempDir {
    pub fn new(name: &str) -> Self {
        static COUNTER: AtomicU32 = AtomicU32::new(0);
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../tests/.tmp")
            // Short: the socket of the agent lies in here, and macOS takes 103 bytes for its path.
            .join(format!(
                "{name}-{}-{}",
                std::process::id(),
                COUNTER.fetch_add(1, Ordering::Relaxed)
            ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        // Whatever the umask says: the agent refuses a folder that a group can change.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        Self(path.canonicalize().unwrap())
    }

    pub fn path(&self) -> &Path {
        &self.0
    }

    /// The protocol form of a path below this folder.
    pub fn protocol(&self, relative: &str) -> String {
        let base = hangar_backup_agent::paths::to_protocol(&self.0).unwrap();
        if relative.is_empty() {
            base
        } else {
            format!("{base}/{relative}")
        }
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        #[cfg(unix)]
        make_writable(&self.0);
        // A thread of the agent may still be writing its status: the folder goes a moment later.
        for _ in 0..200 {
            match std::fs::remove_dir_all(&self.0) {
                Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                _ => return,
            }
        }
    }
}

/// A restore gives folders their permissions back, and nothing goes from one nobody may write to.
#[cfg(unix)]
fn make_writable(folder: &Path) {
    use std::os::unix::fs::PermissionsExt as _;
    let Ok(meta) = std::fs::symlink_metadata(folder) else {
        return;
    };
    if !meta.is_dir() {
        return;
    }
    let mode = meta.permissions().mode() | 0o700;
    let _ = std::fs::set_permissions(folder, std::fs::Permissions::from_mode(mode));
    for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        make_writable(&entry.path());
    }
}

/// Folders inside each other below `top`, each named `d`, with the file `f` in the last one. Made
/// one after the other: the path soon gets longer than some systems take.
#[allow(dead_code)]
pub fn make_deep(top: &Path, levels: usize) {
    #[cfg(unix)]
    {
        use rustix::fs::{mkdirat, open, openat, Mode, OFlags};
        std::fs::create_dir_all(top).unwrap();
        let flags = OFlags::RDONLY | OFlags::DIRECTORY;
        let mut at = open(top, flags, Mode::empty()).unwrap();
        for _ in 0..levels {
            mkdirat(&at, "d", Mode::RWXU).unwrap();
            at = openat(&at, "d", flags, Mode::empty()).unwrap();
        }
        let how = OFlags::WRONLY | OFlags::CREATE;
        let file = openat(&at, "f", how, Mode::RUSR | Mode::WUSR).unwrap();
        std::io::Write::write_all(&mut std::fs::File::from(file), b"deep").unwrap();
    }
    #[cfg(windows)]
    {
        let mut at = top.canonicalize().unwrap_or_else(|_| {
            std::fs::create_dir_all(top).unwrap();
            top.canonicalize().unwrap()
        });
        for _ in 0..levels {
            at.push("d");
            std::fs::create_dir(&at).unwrap();
        }
        std::fs::write(at.join("f"), "deep").unwrap();
    }
}

/// Removes what [`make_deep`] made, or a restore of it: the standard library calls itself once for
/// every level, which the stack of a test does not hold.
#[allow(dead_code)]
pub fn remove_deep(top: &Path) {
    #[cfg(unix)]
    {
        let removed = std::process::Command::new("rm")
            .arg("-rf")
            .arg(top)
            .status();
        assert!(removed.unwrap().success());
    }
    #[cfg(windows)]
    {
        let Ok(mut at) = top.canonicalize() else {
            return;
        };
        let top = at.clone();
        while at.join("d").is_dir() {
            at.push("d");
        }
        loop {
            let _ = std::fs::remove_file(at.join("f"));
            std::fs::remove_dir(&at).unwrap();
            if at == top {
                return;
            }
            at.pop();
        }
    }
}

/// The ticket of a file.
fn ticket(path: &str) -> ReadTicket {
    ReadTicket::from_bytes(*ChunkId::of(path.as_bytes()).as_bytes())
}

fn trial_paths(state: &State) -> Vec<String> {
    let mut paths = Vec::new();
    for command in &state.commands {
        if let Action::TryRestore { paths: of, .. } = &command.action {
            paths.extend(of.iter().cloned());
        }
    }
    paths
}

/// What the backup holds of a file, or the file itself when it does not have it or not whole.
fn held(state: &State, path: &str) -> Vec<u8> {
    let entries = state.restore_pages.iter().flatten();
    let entry = entries.into_iter().find(|entry| entry.path == path);
    if let Some(EntryKind::File { size, chunks }) = entry.map(|entry| &entry.kind) {
        let known = chunks
            .iter()
            .filter_map(|chunk| state.chunks.get(&chunk.id));
        let content: Vec<u8> = known.flatten().copied().collect();
        if content.len() as u64 == *size {
            return content;
        }
    }
    std::fs::read(on_disk(path)).unwrap_or_default()
}

/// As the agent does it: `/C:/a` is `C:\a`.
fn on_disk(path: &str) -> std::path::PathBuf {
    match cfg!(windows) {
        true => path.trim_start_matches('/').into(),
        false => path.into(),
    }
}

#[derive(Default)]
pub struct State {
    pub jobs: Vec<Job>,
    pub revision: i64,
    pub commands: Vec<Command>,
    pub results: Vec<(i64, CommandResult)>,
    pub chunks: HashMap<ChunkId, Vec<u8>>,
    pub pages: Vec<EntryPage>,
    pub blocks: Vec<ImagePage>,
    pub starts: Vec<StartRun>,
    pub progress: Vec<Progress>,
    pub finish: Option<FinishRun>,
    /// Every end that was taken.
    pub finishes: Vec<FinishRun>,
    pub cancel: bool,
    /// What the config says of the reasons.
    pub takes_reasons: bool,
    /// The next upload loses its connection after the first part of the body.
    pub drop_next_put: bool,
    pub put_attempts: u32,
    /// An error status for the next uploads: `(status, how many)`.
    pub put_error: Option<(u16, u32)>,
    pub missing_delay: Duration,
    /// What a restore finds: the pages of the list, and content in place of a chunk's own.
    pub restore_pages: Vec<Vec<Entry>>,
    /// How often a page of the list was asked for.
    pub restore_page_asks: u32,
    pub swapped: HashMap<ChunkId, Vec<u8>>,
    /// What the agent showed of the files of a trial, and whether it was right.
    pub shown: Vec<(String, bool)>,
    /// So many proofs are told that the server is still reading.
    pub proof_checks: u32,
    /// A page of the list that gets this status instead.
    pub restore_page_error: Option<(u32, u16)>,
    /// A page of the list that is not answered until this is taken away.
    pub restore_page_held: Option<u32>,
    /// So many requests of a restore are told that the protocol does not fit.
    pub restore_outdated: u32,
    /// An error status for the next results: `(status, how many)`.
    pub result_error: Option<(u16, u32)>,
    pub polls_working: Vec<String>,
    /// The code an invite must carry.
    pub invite_code: Option<String>,
    pub enrolled: Vec<(String, Platform)>,
    pub violations: Vec<String>,
    pub polls: u32,
    /// Commands stay in the list after their result, as when an answer got lost.
    pub keep_commands: bool,
    /// Polls get a 401 that is not the server's own "token" error, as from a proxy.
    pub poll_proxy_401: bool,
    /// An error status for the next ends of a run: `(status, how many)`.
    pub finish_error: Option<(u16, u32)>,
    pub finish_attempts: u32,
    /// What the config says of pauses, and the pause itself.
    pub takes_pause: bool,
    pub limits: hangar_backup_protocol::agent::DeviceLimits,
    pub pause: Option<Pause>,
    /// Set as the pause, with a new revision, once the agent asks which chunks are missing.
    pub pause_at_query: Option<Pause>,
    /// What the agent told of pauses made at the computer.
    pub device_pauses: Vec<DevicePause>,
    /// An error status for the next of them: `(status, how many)`.
    pub pause_error: Option<(u16, u32)>,
    /// The clock of the server is this far ahead, in seconds.
    pub clock_ahead: i64,
}

pub struct Mock {
    pub state: Arc<Mutex<State>>,
    pub address: String,
    task: JoinHandle<()>,
}

impl Drop for Mock {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Mock {
    pub fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub async fn start() -> Self {
        Self::serve(None).await
    }

    pub async fn start_tls(config: Arc<rustls::ServerConfig>) -> Self {
        Self::serve(Some(tokio_rustls::TlsAcceptor::from(config))).await
    }

    async fn serve(acceptor: Option<tokio_rustls::TlsAcceptor>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let state = Arc::new(Mutex::new(State::default()));
        let shared = state.clone();
        let task = tokio::spawn(async move {
            loop {
                let Ok((stream, _)) = listener.accept().await else {
                    return;
                };
                let (state, acceptor) = (shared.clone(), acceptor.clone());
                tokio::spawn(async move {
                    match acceptor {
                        Some(acceptor) => {
                            if let Ok(stream) = acceptor.accept(stream).await {
                                connection(stream, state).await;
                            }
                        }
                        None => connection(stream, state).await,
                    }
                });
            }
        });
        Self {
            state,
            address: format!("http://127.0.0.1:{port}"),
            task,
        }
    }
}

async fn connection<S: AsyncRead + AsyncWrite + Unpin + Send + 'static>(
    stream: S,
    state: Arc<Mutex<State>>,
) {
    let service = service_fn(move |request| handle(state.clone(), request));
    let _ = http1::Builder::new()
        .serve_connection(TokioIo::new(stream), service)
        .await;
}

type Answer = Result<Response<Full<Bytes>>, io::Error>;

fn json<T: Serialize>(value: &T) -> Answer {
    Ok(Response::builder()
        .header("content-type", "application/json")
        .body(Full::new(serde_json::to_vec(value).unwrap().into()))
        .unwrap())
}

/// What the real server says when there is nothing to say.
fn nothing() -> Answer {
    Ok(Response::builder()
        .status(204)
        .body(Full::default())
        .unwrap())
}

fn status(code: u16) -> Answer {
    // The one error code the agent acts on: an unknown token.
    coded(code, if code == 401 { "token" } else { "mock" })
}

fn coded(code: u16, text: &str) -> Answer {
    let body = format!(r#"{{"code":"{text}","message":"mock"}}"#);
    let mut response = Response::builder().status(code);
    if code == 429 {
        response = response.header("retry-after", "0");
    }
    Ok(response.body(Full::new(body.into())).unwrap())
}

fn parse<T: DeserializeOwned>(body: &[u8]) -> Option<T> {
    serde_json::from_slice(body).ok()
}

async fn handle(state: Arc<Mutex<State>>, request: Request<Incoming>) -> Answer {
    let lock = || state.lock().unwrap_or_else(PoisonError::into_inner);
    let (parts, mut body) = request.into_parts();
    let path = parts.uri.path().to_owned();
    let query = parts.uri.query().unwrap_or("").to_owned();
    let Some(route) = path.strip_prefix("/agent/v1") else {
        return status(404);
    };
    let header = |name: &str| {
        parts
            .headers
            .get(name)
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned)
    };
    if header(PROTOCOL_HEADER).as_deref() != Some("1") {
        lock()
            .violations
            .push(format!("protocol header on {route}"));
    }
    let bearer = format!("Bearer {TOKEN}");
    if route != "/enroll" && header("authorization").as_deref() != Some(bearer.as_str()) {
        lock().violations.push(format!("token on {route}"));
        return status(401);
    }

    // A chunk upload loses its connection after its first part, when told to.
    if parts.method == Method::PUT && route.starts_with("/chunks/") {
        let first = body.frame().await;
        let mut data = match first {
            Some(Ok(frame)) => frame.into_data().map(|d| d.to_vec()).unwrap_or_default(),
            _ => Vec::new(),
        };
        {
            let mut state = lock();
            state.put_attempts += 1;
            if std::mem::take(&mut state.drop_next_put) {
                return Err(io::Error::other("connection lost"));
            }
            if let Some((code, left)) = &mut state.put_error {
                if *left > 0 {
                    *left -= 1;
                    let code = *code;
                    return status(code);
                }
            }
        }
        let rest = body
            .collect()
            .await
            .map(|b| b.to_bytes())
            .unwrap_or_default();
        data.extend_from_slice(&rest);
        let Some(id) = route
            .strip_prefix("/chunks/")
            .and_then(|id| id.parse::<ChunkId>().ok())
        else {
            return status(400);
        };
        if ChunkId::of(&data) != id || !query.starts_with("run_id=1") {
            return status(400);
        }
        lock().chunks.insert(id, data);
        return nothing();
    }
    let bytes = body
        .collect()
        .await
        .map(|b| b.to_bytes())
        .unwrap_or_default();

    match (&parts.method, route) {
        (&Method::PUT, "/pause") => {
            let Some(told) = parse::<DevicePause>(&bytes) else {
                return status(400);
            };
            let mut state = lock();
            if let Some((code, left)) = &mut state.pause_error {
                if *left > 0 {
                    *left -= 1;
                    let code = *code;
                    return status(code);
                }
            }
            // As the server: what was made at the computer counts from then on.
            let now = jiff::Timestamp::now().as_millisecond() + state.clock_ahead * 1000;
            let since = now - i64::try_from(told.seconds_ago).unwrap() * 1000;
            state.pause = told.pause.map(|pause| Pause {
                since_ms: since,
                until_ms: pause.minutes.map(|m| since + i64::from(m) * 60_000),
                by: PausedBy::Device,
            });
            state.device_pauses.push(told);
            state.revision += 1;
            nothing()
        }
        (&Method::POST, "/enroll") => {
            let Some(request) = parse::<serde_json::Value>(&bytes) else {
                return status(400);
            };
            let mut state = lock();
            let code = request["code"].as_str().unwrap_or_default();
            if state.invite_code.as_deref() != Some(code) {
                return status(403);
            }
            state.invite_code = None;
            let platform = serde_json::from_value(request["platform"].clone()).unwrap();
            let name = request["name"].as_str().unwrap_or_default().to_owned();
            state.enrolled.push((name, platform));
            json(&EnrollResponse {
                device_id: 7,
                token: DeviceToken(TOKEN.into()),
            })
        }
        (&Method::GET, "/poll") => {
            {
                let mut state = lock();
                state.polls += 1;
                if state.poll_proxy_401 {
                    return coded(401, "proxy");
                }
            }
            let revision = query
                .split('&')
                .find_map(|pair| pair.strip_prefix("revision="))
                .and_then(|value| value.parse::<i64>().ok())
                .unwrap_or(-1);
            let working: Vec<i64> = query
                .split('&')
                .find_map(|pair| pair.strip_prefix("working="))
                .unwrap_or_default()
                .split(',')
                .filter_map(|id| id.parse().ok())
                .collect();
            let response = {
                let mut state = lock();
                if !working.is_empty() {
                    state.polls_working.push(format!("{working:?}"));
                }
                PollResponse {
                    config: (revision != state.revision).then(|| AgentConfig {
                        revision: state.revision,
                        jobs: state.jobs.clone(),
                        takes_reasons: state.takes_reasons,
                        takes_pause: state.takes_pause,
                        pause: state.pause,
                        limits: state.limits,
                        ..AgentConfig::default()
                    }),
                    commands: state
                        .commands
                        .iter()
                        .filter(|command| !working.contains(&command.id))
                        .cloned()
                        .collect(),
                }
            };
            if response.config.is_none() && response.commands.is_empty() {
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            let mut answer = json(&response)?;
            let ahead = lock().clock_ahead;
            if ahead != 0 {
                let now = jiff::Timestamp::now().as_second() + ahead;
                let now = jiff::Timestamp::from_second(now).unwrap();
                let date = jiff::fmt::rfc2822::DateTimePrinter::new()
                    .timestamp_to_rfc9110_string(&now)
                    .unwrap();
                answer.headers_mut().insert("date", date.parse().unwrap());
            }
            Ok(answer)
        }
        (&Method::GET, route) if route.ends_with("/proof") => {
            let state = lock();
            let files = trial_paths(&state).into_iter().map(|path| FileToProve {
                size: held(&state, &path).len() as u64,
                path,
            });
            json(&ProofRequest {
                nonce: Nonce::from_bytes([7; 32]),
                files: files.collect(),
            })
        }
        (&Method::POST, route) if route.ends_with("/proof") => {
            let Some(given) = parse::<FileProof>(&bytes) else {
                return status(400);
            };
            let mut state = lock();
            // A large file takes the server more than one request.
            if state.proof_checks > 0 {
                state.proof_checks -= 1;
                return json(&ProofAnswer {
                    state: ProofState::Checking,
                    enough: false,
                    ticket: None,
                });
            }
            let content = held(&state, &given.path);
            let nonce = Nonce::from_bytes([7; 32]);
            let mut prover = Prover::new(&nonce, &given.path, content.len() as u64);
            prover.update(&content);
            let proven = prover.finish() == given.proof;
            let ticket = proven.then(|| ticket(&given.path));
            state.shown.push((given.path, proven));
            let mut taken = Taken::default();
            let proven_files = state.shown.iter().filter(|(_, proven)| *proven);
            proven_files.for_each(|(path, _)| taken.add(held(&state, path).len() as u64));
            json(&ProofAnswer {
                state: match proven {
                    true => ProofState::Proven,
                    false => ProofState::Refused,
                },
                enough: taken.is_enough(),
                ticket,
            })
        }
        (&Method::GET, route) if route.starts_with("/commands/") => {
            let page = query
                .strip_prefix("page=")
                .and_then(|page| page.parse().ok());
            let Some(page) = page else {
                return status(400);
            };
            let is_list = !route.contains("/chunks/");
            while is_list && lock().restore_page_held == Some(page) {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            let mut state = lock();
            if state.restore_outdated > 0 {
                state.restore_outdated -= 1;
                return status(426);
            }
            // The files of a trial open with their tickets only.
            let shown = state.shown.iter().filter(|(_, proven)| *proven);
            let tickets: Vec<ReadTicket> = shown.map(|(path, _)| ticket(path)).collect();
            let sent = header(READ_TICKETS_HEADER).map(|value| ReadTicket::split(&value));
            let is_trial = state.commands.iter().any(|command| {
                matches!(command.action, Action::TryRestore { .. })
                    && route.starts_with(&format!("/commands/{}/", command.id))
            });
            if is_trial && sent != Some(tickets) {
                state.violations.push(format!("tickets on {route}"));
                return status(409);
            }
            match route.split_once("/chunks/") {
                Some((_, id)) => {
                    let Ok(id) = id.parse::<ChunkId>() else {
                        return status(400);
                    };
                    let content = state.swapped.get(&id).or_else(|| state.chunks.get(&id));
                    match content {
                        Some(content) => Ok(Response::new(Full::new(content.clone().into()))),
                        None => status(410),
                    }
                }
                None if state.restore_page_error.is_some_and(|(bad, _)| bad == page) => {
                    status(state.restore_page_error.map_or(500, |(_, code)| code))
                }
                None => {
                    state.restore_page_asks += 1;
                    let entries = state.restore_pages.get(page as usize).cloned();
                    json(&EntryPageResponse {
                        page,
                        next_page: entries.is_some().then_some(page + 1),
                        entries: entries.unwrap_or_default(),
                    })
                }
            }
        }
        (&Method::POST, route) if route.starts_with("/commands/") => {
            let id = route
                .trim_start_matches("/commands/")
                .trim_end_matches("/result")
                .parse::<i64>()
                .unwrap_or(-1);
            let Some(result) = parse::<CommandResult>(&bytes) else {
                return status(400);
            };
            let mut state = lock();
            if let Some((code, left)) = &mut state.result_error {
                if *left > 0 {
                    *left -= 1;
                    let code = *code;
                    return status(code);
                }
            }
            if !state.keep_commands {
                state.commands.retain(|command| command.id != id);
            }
            state.results.push((id, result));
            nothing()
        }
        (&Method::POST, "/runs") => {
            let Some(start) = parse::<StartRun>(&bytes) else {
                return status(400);
            };
            lock().starts.push(start);
            json(&StartedRun {
                run_id: 1,
                kind: BackupKind::Full,
                baseline: None,
                resumes: None,
                chunk_seed: SEED,
            })
        }
        (&Method::POST, "/chunks/missing") => {
            let Some(query) = parse::<ChunkQuery>(&bytes) else {
                return status(400);
            };
            let delay = {
                let mut state = lock();
                if let Some(pause) = state.pause_at_query.take() {
                    state.pause = Some(pause);
                    state.revision += 1;
                }
                state.missing_delay
            };
            tokio::time::sleep(delay).await;
            let state = lock();
            if query.run_id != 1 || query.ids.len() > MAX_CHUNK_QUERY {
                return status(400);
            }
            let ids = query
                .ids
                .into_iter()
                .filter(|id| !state.chunks.contains_key(id))
                .collect();
            json(&MissingChunks { ids })
        }
        (&Method::POST, "/runs/1/entries") => {
            let Some(page) = parse::<EntryPage>(&bytes) else {
                return status(400);
            };
            let mut state = lock();
            let complete = page.entries.iter().all(|entry| match &entry.kind {
                EntryKind::File { chunks, .. } => chunks
                    .iter()
                    .all(|chunk| state.chunks.contains_key(&chunk.id)),
                _ => entry.validate().is_ok(),
            });
            if !complete {
                return status(422);
            }
            if page.page as usize != state.pages.len() {
                return status(409);
            }
            state.pages.push(page);
            nothing()
        }
        (&Method::POST, "/runs/1/blocks") => {
            let Some(page) = parse::<ImagePage>(&bytes) else {
                return status(400);
            };
            lock().blocks.push(page);
            nothing()
        }
        (&Method::POST, "/runs/1/progress") => {
            let Some(progress) = parse::<Progress>(&bytes) else {
                return status(400);
            };
            let mut state = lock();
            state.progress.push(progress);
            json(&ProgressResponse {
                cancel: state.cancel,
            })
        }
        (&Method::POST, "/runs/1/finish") => {
            let Some(finish) = parse::<FinishRun>(&bytes) else {
                return status(400);
            };
            let mut state = lock();
            state.finish_attempts += 1;
            if let Some((code, left)) = &mut state.finish_error {
                if *left > 0 {
                    *left -= 1;
                    let code = *code;
                    return status(code);
                }
            }
            if finish.state.has_snapshot()
                && finish.pages as usize != state.pages.len() + state.blocks.len()
            {
                return status(422);
            }
            state.finishes.push(finish.clone());
            state.finish = Some(finish);
            nothing()
        }
        _ => status(404),
    }
}

pub fn job(id: i64, paths: Vec<String>, excludes: &[&str]) -> Job {
    Job {
        id,
        device_id: 7,
        settings: JobSettings {
            name: "test".into(),
            enabled: true,
            method: Default::default(),
            paths,
            excludes: excludes.iter().map(|e| (*e).to_owned()).collect(),
            schedules: Vec::new(),
            retention: Retention::default(),
            image: None,
            hooks: None,
            on_connect: None,
        },
    }
}

/// Every wait short enough for a test.
pub fn fast() -> Timing {
    Timing {
        request_limit: Duration::from_secs(10),
        attempt_timeout: Duration::from_secs(5),
        connect_timeout: Duration::from_secs(2),
        retry_first: Duration::from_millis(10),
        retry_max: Duration::from_millis(50),
        retry_after_max: Duration::from_secs(1),
        poll_timeout: Duration::from_secs(5),
        poll_error_first: Duration::from_millis(10),
        poll_error_max: Duration::from_millis(100),
        protocol_wait: Duration::from_millis(100),
        poll_min_gap: Duration::from_millis(20),
        progress_interval: Duration::from_millis(50),
        schedule_interval: Duration::from_millis(50),
        final_limit: Duration::from_secs(2),
        settle: Duration::from_secs(3),
        listing_limit: Duration::from_millis(500),
        measure_limit: Duration::from_secs(10),
        owed_limit: Duration::from_secs(30),
        hold_limit: Duration::from_secs(60),
        unreachable_after: Duration::from_secs(3600),
        removed_wait: Duration::from_millis(200),
    }
}

pub fn settings(dir: &Path) -> Settings {
    // The agent starts only in a folder that others cannot change; below the test folders they could.
    #[cfg(windows)]
    if dir.exists() {
        close_to_others(dir);
    }
    Settings {
        timing: fast(),
        ..Settings::new(dir.to_owned())
    }
}

pub struct Agent {
    stop: Option<tokio::sync::oneshot::Sender<()>>,
    task: JoinHandle<Result<(), hangar_backup_agent::ServiceError>>,
}

impl Agent {
    pub fn start(settings: Settings) -> Self {
        let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
        let task = tokio::spawn(async move {
            hangar_backup_agent::run(&settings, async {
                let _ = stopped.await;
            })
            .await
        });
        Self {
            stop: Some(stop),
            task,
        }
    }

    pub async fn stop(mut self) -> Result<(), hangar_backup_agent::ServiceError> {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        tokio::time::timeout(Duration::from_secs(20), &mut self.task)
            .await
            .expect("the agent did not stop")
            .unwrap()
    }

    pub async fn ended(&mut self) -> Result<(), hangar_backup_agent::ServiceError> {
        tokio::time::timeout(Duration::from_secs(20), &mut self.task)
            .await
            .expect("the agent did not end")
            .unwrap()
    }
}

/// Waits until `done` holds for the mock's state.
pub async fn until(mock: &Mock, what: &str, done: impl Fn(&State) -> bool) {
    for _ in 0..600 {
        if done(&mock.state()) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("timeout waiting for: {what}");
}

/// The entries of every page, in the order sent.
pub fn entries(state: &State) -> Vec<Entry> {
    state
        .pages
        .iter()
        .flat_map(|page| page.entries.clone())
        .collect()
}

pub fn run_command(id: i64, job_id: i64) -> Command {
    Command {
        id,
        action: Action::RunJob {
            job_id,
            kind: BackupKind::Full,
        },
    }
}

/// Puts the contents of an entry back together from the chunks the mock holds.
pub fn restore(state: &State, entry: &Entry) -> Vec<u8> {
    let EntryKind::File { chunks, size } = &entry.kind else {
        panic!("not a file");
    };
    let data: Vec<u8> = chunks
        .iter()
        .flat_map(|chunk| state.chunks[&chunk.id].clone())
        .collect();
    assert_eq!(data.len() as u64, *size);
    data
}

/// Deterministic bytes that do not compress or repeat.
pub fn pseudo(len: usize, seed: u64) -> Vec<u8> {
    let mut state = seed;
    (0..len)
        .map(|_| {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (state >> 33) as u8
        })
        .collect()
}
