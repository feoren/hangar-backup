//! The whole program, played by a script: a console that answers what it sees, a computer whose
//! disks are memory, and a server with a certificate of its own that speaks the routes of the
//! boot stick over real TLS.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bytes::Bytes;
use hangar_backup_disk::testing::{gpt_disk_of, BASIC, EFI};
use hangar_backup_protocol::disk::{
    DiskId, DiskInfo, DiskPartition, DiskRefusal, RescueKey, RescueResult,
};
use hangar_backup_protocol::{ChunkId, Fingerprint, PROTOCOL_VERSION};
use http_body_util::{BodyExt as _, Full};
use hyper::body::Incoming;
use hyper::service::service_fn;
use hyper::{Request, Response};
use hyper_util::rt::TokioIo;
use tokio::runtime::Runtime;
use tokio_rustls::rustls::pki_types::{PrivateKeyDer, PrivatePkcs8KeyDer};
use tokio_rustls::TlsAcceptor;

use super::flow::{self, parse_never, Card, Config, Exit, Machine, Never};
use super::screen::{layout, Key, Screen, Term};
use super::state;
use super::texts::{LANGUAGES, T};
use crate::disks::write::memory::{Disk, Image};
use crate::disks::write::Target;
use crate::disks::DiskError;
use crate::testutil::TempDir;
use crate::timing::Timing;

const MIB: usize = 1024 * 1024;
const TOKEN: &str = "rescue-token-that-is-never-shown";

struct Server {
    image: Image,
    code: Mutex<String>,
    /// What a certificate's start in the code has to be.
    fingerprint: Fingerprint,
    requests: Mutex<Vec<String>>,
    results: Mutex<Vec<RescueResult>>,
    down: AtomicBool,
    revoked: AtomicBool,
    /// After so many chunks `down` or `revoked` is set, once.
    break_after: AtomicUsize,
    revoke_instead: AtomicBool,
    chunks_given: AtomicUsize,
    source_serial: String,
    /// The sector size the list of images names.
    sector: Mutex<Option<u32>>,
    /// Typed at the console while the server takes the result.
    ahead: Ahead,
}

type Ahead = Arc<Mutex<VecDeque<Key>>>;

impl Server {
    fn posted_code(&self) -> usize {
        let requests = self.requests.lock().unwrap();
        requests
            .iter()
            .filter(|r| r.starts_with("POST ") && r.contains("/session"))
            .count()
    }

    fn was_left(&self) -> bool {
        let requests = self.requests.lock().unwrap();
        requests
            .iter()
            .any(|r| r == "DELETE /api/v1/rescue/session")
    }

    fn answer(&self, method: &str, path: &str, query: &str, body: &[u8]) -> (u16, Vec<u8>) {
        let error = |status: u16, code: &str| {
            let body = format!(r#"{{"code":"{code}","message":""}}"#);
            (status, body.into_bytes())
        };
        let json = |value: serde_json::Value| (200, value.to_string().into_bytes());
        if path == "/api/v1/health" {
            return json(serde_json::json!({ "protocol_version": PROTOCOL_VERSION }));
        }
        let page = query.strip_prefix("page=").and_then(|p| p.parse().ok());
        if path == "/api/v1/rescue/session" && method == "DELETE" {
            return (204, Vec::new());
        }
        if path == "/api/v1/rescue/session" {
            let typed: serde_json::Value = serde_json::from_slice(body).unwrap();
            let typed = RescueKey::read(typed["code"].as_str().unwrap());
            return match typed.map(|key| key.code()) {
                Ok(code) if code == *self.code.lock().unwrap() => {
                    self.revoked.store(false, Ordering::SeqCst);
                    json(serde_json::json!(
                        { "token": TOKEN, "expires_ms": 1, "device_name": "Office PC" }
                    ))
                }
                _ => error(403, "rescue_code"),
            };
        }
        if self.revoked.load(Ordering::SeqCst) {
            return error(401, "token");
        }
        let bytes: u64 = self.image.pages[0].parts[0].len;
        if path == "/api/v1/rescue/images" {
            return json(serde_json::json!({ "images": [{
                "snapshot_id": 8, "job_name": "A file", "snapshot_at": 1_798_000_100,
                "bytes": bytes,
            }, {
                "sector": *self.sector.lock().unwrap(),
                "snapshot_id": 7, "job_name": "Whole \u{202e}disk\x1b[2J", "snapshot_at": 1_798_000_000,
                "bytes": bytes, "disk": { "serial": self.source_serial, "bytes": bytes },
            }] }));
        }
        if path == "/api/v1/rescue/images/7/result" && method == "POST" {
            let result = serde_json::from_slice(body).unwrap();
            self.results.lock().unwrap().push(result);
            self.ahead.lock().unwrap().push_back(Key::Enter);
            return (204, Vec::new());
        }
        if path == "/api/v1/rescue/images/7/blocks" {
            let page = page.and_then(|page: usize| self.image.pages.get(page));
            return page.map_or_else(
                || error(404, "not_found"),
                |page| json(serde_json::to_value(page).unwrap()),
            );
        }
        if let Some(id) = path.strip_prefix("/api/v1/rescue/images/7/chunks/") {
            let id: ChunkId = serde_json::from_value(serde_json::json!(id)).unwrap();
            let given = self.chunks_given.fetch_add(1, Ordering::SeqCst);
            if self.break_after.load(Ordering::SeqCst) == given + 1 {
                if self.revoke_instead.load(Ordering::SeqCst) {
                    self.revoked.store(true, Ordering::SeqCst);
                    return error(401, "token");
                }
                self.down.store(true, Ordering::SeqCst);
            }
            return (200, self.image.chunks[&id].to_vec());
        }
        error(404, "not_found")
    }
}

/// 24 MiB with two partitions and data that differs from block to block.
fn source() -> Vec<u8> {
    let sectors = 24 * MIB as u64 / 512;
    let partitions = [(EFI, 2048, 4095), (BASIC, 4096, sectors - 2048)];
    let mut bytes = gpt_disk_of(512, sectors, &partitions);
    for (at, byte) in bytes.iter_mut().enumerate().take(22 * MIB).skip(MIB) {
        *byte = (at / 4096 + at) as u8 | 1;
    }
    bytes
}

fn start(runtime: &Runtime, source_serial: &str) -> (Arc<Server>, String) {
    let signed = rcgen::generate_simple_self_signed(vec!["127.0.0.1".to_owned()]).unwrap();
    let certificate = signed.cert.der().clone();
    let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(signed.signing_key.serialize_der()));
    let fingerprint = hangar_backup_tls::fingerprint(&certificate);
    let provider = Arc::new(tokio_rustls::rustls::crypto::aws_lc_rs::default_provider());
    let tls = tokio_rustls::rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![certificate], key)
        .unwrap();
    let server = Arc::new(Server {
        image: Image::of(&source(), 3),
        code: Mutex::new(RescueKey::new([7; 10], Some(&fingerprint)).code()),
        fingerprint,
        requests: Mutex::default(),
        results: Mutex::default(),
        down: AtomicBool::new(false),
        revoked: AtomicBool::new(false),
        break_after: AtomicUsize::new(0),
        revoke_instead: AtomicBool::new(false),
        chunks_given: AtomicUsize::new(0),
        source_serial: source_serial.to_owned(),
        sector: Mutex::default(),
        ahead: Ahead::default(),
    });
    let listener = runtime
        .block_on(tokio::net::TcpListener::bind("127.0.0.1:0"))
        .unwrap();
    let address = format!("127.0.0.1:{}", listener.local_addr().unwrap().port());
    let (serving, acceptor) = (server.clone(), TlsAcceptor::from(Arc::new(tls)));
    runtime.spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let (server, acceptor) = (serving.clone(), acceptor.clone());
            tokio::spawn(async move {
                let Ok(stream) = acceptor.accept(stream).await else {
                    return;
                };
                let service = service_fn(move |request: Request<Incoming>| {
                    let server = server.clone();
                    async move {
                        if server.down.load(Ordering::SeqCst) {
                            return Err(std::io::Error::other("down"));
                        }
                        let (head, body) = request.into_parts();
                        let body = body.collect().await.map_err(std::io::Error::other)?;
                        let (method, path) = (head.method.to_string(), head.uri.path());
                        server
                            .requests
                            .lock()
                            .unwrap()
                            .push(format!("{method} {path}"));
                        let query = head.uri.query().unwrap_or_default();
                        let (status, body) = server.answer(&method, path, query, &body.to_bytes());
                        Ok(Response::builder()
                            .status(status)
                            .body(Full::new(Bytes::from(body)))
                            .unwrap_or_else(|_: hyper::http::Error| unreachable!()))
                    }
                });
                let _ = hyper::server::conn::http1::Builder::new()
                    .serve_connection(TokioIo::new(stream), service)
                    .await;
            });
        }
    });
    (server, address)
}

type Act = Box<dyn FnMut()>;

/// Waits for a screen that holds `see`, does `act` and types `keys`.
struct Step {
    see: String,
    keys: Vec<Key>,
    act: Option<Act>,
}

#[derive(Default)]
struct Script {
    steps: VecDeque<Step>,
    typing: VecDeque<Key>,
    screen: String,
    seen: Vec<String>,
    /// Typed before it was asked for.
    ahead: Ahead,
}

impl Script {
    fn when(mut self, see: &str, keys: Vec<Key>) -> Self {
        self.steps.push_back(Step {
            see: see.to_owned(),
            keys,
            act: None,
        });
        self
    }

    fn act(mut self, see: &str, act: impl FnMut() + 'static) -> Self {
        self.steps.push_back(Step {
            see: see.to_owned(),
            keys: Vec::new(),
            act: Some(Box::new(act)),
        });
        self
    }

    fn all(&self) -> String {
        self.seen.join("\n")
    }
}

impl Term for Script {
    fn flush(&mut self) {
        self.ahead.lock().unwrap().clear();
    }

    fn size(&self) -> (usize, usize) {
        (80, 25)
    }

    fn draw(&mut self, screen: &Screen) {
        let rows: Vec<String> = layout(screen, 80, 25)
            .into_iter()
            .map(|row| row.text.trim().to_owned())
            .filter(|text| !text.is_empty())
            .collect();
        self.screen = rows.join(" ");
        self.seen.push(self.screen.clone());
    }

    fn key(&mut self, wait: Option<Duration>) -> Option<Key> {
        loop {
            let early = self.ahead.lock().unwrap().pop_front();
            if let Some(key) = early.or_else(|| self.typing.pop_front()) {
                return Some(key);
            }
            let ready = self
                .steps
                .front()
                .is_some_and(|step| self.screen.contains(&step.see));
            if !ready {
                assert!(
                    wait.is_some(),
                    "nothing to type for: {}\nwaiting for: {:?}",
                    self.screen,
                    self.steps.front().map(|step| &step.see)
                );
                return None;
            }
            let mut step = self.steps.pop_front()?;
            if let Some(act) = &mut step.act {
                act();
            }
            self.typing = step.keys.into();
        }
    }
}

fn typed(text: &str) -> Vec<Key> {
    let mut keys: Vec<Key> = text.chars().map(Key::Char).collect();
    keys.push(Key::Enter);
    keys
}

fn enter() -> Vec<Key> {
    vec![Key::Enter]
}

/// The disk; the second says that it stops answering once the start of a table is on it.
struct Shared(Rc<RefCell<Disk>>, bool, bool);

impl Target for Shared {
    fn len(&self) -> u64 {
        self.0.borrow().len()
    }
    fn sector(&self) -> u32 {
        512
    }
    fn write_at(&mut self, at: u64, bytes: &[u8]) -> std::io::Result<()> {
        if self.2 {
            return Err(std::io::Error::other("the disk is gone"));
        }
        self.0.borrow_mut().write_at(at, bytes)?;
        self.2 = self.1 && at == 0 && bytes.len() <= 1024 && bytes.iter().any(|b| *b != 0);
        Ok(())
    }
    fn read_at(&mut self, at: u64, bytes: &mut [u8]) -> std::io::Result<()> {
        if self.2 {
            return Err(std::io::Error::other("the disk is gone"));
        }
        self.0.borrow_mut().read_at(at, bytes)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

struct Computer {
    disks: Vec<(DiskInfo, Rc<RefCell<Disk>>)>,
    never: Option<Vec<Never>>,
    opened: Vec<String>,
    dies: bool,
    cards: Vec<Card>,
    /// What was set and waited for.
    network: Vec<String>,
}

fn disk(name: &str, serial: &str, len: usize) -> (DiskInfo, Rc<RefCell<Disk>>) {
    let info = DiskInfo {
        path: format!("/dev/{name}"),
        model: format!("Model {name}\u{200b}"),
        id: DiskId {
            serial: serial.to_owned(),
            bytes: len as u64,
        },
        sector: 512,
        removable: false,
        system: false,
        partitions: (1..=5)
            .map(|number| DiskPartition {
                number,
                offset: u64::from(number) * MIB as u64,
                bytes: MIB as u64,
                file_system: Some("ntfs".into()),
                mounts: Vec::new(),
            })
            .collect(),
        no_backup: None,
        no_restore: None,
    };
    (info, Rc::new(RefCell::new(Disk::new(len, 512))))
}

fn card(name: &str, addresses: &str) -> Card {
    Card {
        name: name.into(),
        cable: true,
        addresses: addresses.into(),
        gateways: "10.0.0.1".into(),
    }
}

fn computer() -> Computer {
    let mut busy = disk("sdc", "BUSY-3333", 32 * MIB);
    busy.0.no_restore = Some(DiskRefusal::InUse);
    Computer {
        disks: vec![
            disk("sda", "FIRST-1111", 24 * MIB),
            disk("sdb", "SECOND-2222", 32 * MIB),
            busy,
            disk("sdd", "SMALL-4444", 4 * MIB),
            disk("sde", "STICK-5555", 32 * MIB),
            disk("sdf", "BROKEN-6666", 32 * MIB),
        ],
        never: Some(parse_never("/dev/sde\tstick\n/dev/sdf\tunreadable\n")),
        opened: Vec::new(),
        dies: false,
        cards: vec![card("enp1s0", "10.0.0.5/24")],
        network: Vec::new(),
    }
}

impl Machine for Computer {
    fn cards(&mut self) -> Vec<Card> {
        self.cards.clone()
    }
    fn wait_for_address(&mut self) {
        self.network.push("wait".into());
    }
    fn fixed_address(
        &mut self,
        card: &str,
        address: &str,
        gateway: &str,
        _: &str,
    ) -> Result<(), String> {
        self.network.push(format!("{card} {address} {gateway}"));
        Ok(())
    }
    fn dhcp(&mut self, _: &str) {}
    fn clock(&mut self) -> String {
        "2026-12-24T00:00:00Z".into()
    }
    fn set_clock(&mut self, _: &str, _: &str) -> Result<(), String> {
        Ok(())
    }
    fn keyboards(&mut self) -> Vec<(String, String)> {
        vec![("us".into(), "US".into()), ("de".into(), "Deutsch".into())]
    }
    fn set_keyboard(&mut self, _: &str) {}
    fn disks(&mut self) -> Vec<DiskInfo> {
        self.disks.iter().map(|(info, _)| info.clone()).collect()
    }
    fn never(&mut self) -> Option<Vec<Never>> {
        self.never.clone()
    }
    fn open_target(&mut self, id: &DiskId, never: &[DiskId]) -> Result<Box<dyn Target>, DiskError> {
        assert!(!never.contains(id), "the stick itself was to be written");
        assert_eq!(never.len(), 2);
        let (info, disk) = self.disks.iter().find(|(info, _)| info.id == *id).unwrap();
        self.opened.push(info.path.clone());
        Ok(Box::new(Shared(disk.clone(), self.dies, false)))
    }
}

struct Rig {
    runtime: Runtime,
    server: Arc<Server>,
    address: String,
    folder: TempDir,
    computer: Computer,
}

impl Rig {
    fn new(name: &str) -> Self {
        let runtime = Runtime::new().unwrap();
        // The server says the backup is of the second disk: that must choose nothing.
        let (server, address) = start(&runtime, "SECOND-2222");
        Self {
            runtime,
            server,
            address,
            folder: TempDir::new(name),
            computer: computer(),
        }
    }

    fn config(&self) -> Config {
        let timing = Timing {
            request_limit: Duration::from_millis(500),
            attempt_timeout: Duration::from_secs(5),
            connect_timeout: Duration::from_secs(5),
            retry_first: Duration::from_millis(20),
            retry_max: Duration::from_millis(100),
            ..Timing::default()
        };
        Config {
            state: self.folder.path().join("run/session.json"),
            timing,
            bulk: Timing {
                request_limit: Duration::from_secs(60),
                ..timing
            },
            patience: Duration::from_millis(300),
        }
    }

    fn run(&mut self, script: &mut Script) -> Exit {
        script.ahead = self.server.ahead.clone();
        let config = self.config();
        let exit = flow::run(
            script,
            &mut self.computer,
            &config,
            self.runtime.handle().clone(),
        );
        assert!(script.steps.is_empty(), "not all of the script was used");
        assert!(!script.all().contains(TOKEN), "the token was shown");
        exit
    }

    fn code(&self) -> String {
        self.server.code.lock().unwrap().clone()
    }

    fn holds(&self, number: usize) -> Vec<u8> {
        self.computer.disks[number].1.borrow().bytes.clone()
    }

    /// Language, keyboard and network.
    fn begun(&self, script: Script) -> Script {
        script
            .when("Language", enter())
            .when("Keyboard", enter())
            .when("Network", enter())
    }

    /// Up to the list of backups.
    fn signed_in(&self, script: Script) -> Script {
        self.begun(script)
            .when("Your Hangar Backup server", typed(&self.address))
            .when("Code for the boot stick", typed(&self.code()))
    }

    /// Takes the backup and the first disk.
    fn chosen(&self, script: Script) -> Script {
        script
            .when("Backups of Office PC", vec![Key::Down, Key::Enter])
            .when("Disk to write to", enter())
            .when("Check and confirm", typed("1111"))
    }
}

#[test]
fn a_disk_comes_back_after_every_wrong_input() {
    let mut rig = Rig::new("rescue-flow");
    let code = rig.code();
    let mut short = code.clone();
    short.remove(6);
    let wrong = RescueKey::new([9; 10], Some(&rig.server.fingerprint)).code();
    let mut script = Script::default()
        .when("Language", vec![Key::Down, Key::Down, Key::Up, Key::Enter])
        .when("Tastatur", enter())
        .when("Netzwerk", enter())
        .when("Dein Hangar-Backup-Server", typed("http://127.0.0.1"))
        .when("wird nicht benutzt", {
            // The line still holds what was typed.
            let mut keys = vec![Key::Backspace; 16];
            keys.extend(typed(&rig.address));
            keys
        })
        .when("Code für den Boot-Stick", typed(&short))
        .when("Gruppe 2 stimmt nicht", {
            let mut keys = vec![Key::Backspace; 40];
            keys.extend(typed(&wrong));
            keys
        })
        .when("nimmt diesen Code nicht", {
            let mut keys = vec![Key::Backspace; 40];
            keys.extend(typed(&code.to_lowercase()));
            keys
        })
        // The image of a file is listed first and cannot be taken.
        .when(
            "Backups von Office PC",
            vec![Key::Enter, Key::Down, Key::Enter],
        )
        // The first disk is at hand, not the one the server names.
        .when(">   25.1 MB  Model sda", enter())
        .when("Prüfen und bestätigen", typed("2222"))
        .when("Das stimmt nicht", typed("1111"))
        .when("Fertig", enter());
    let exit = rig.run(&mut script);
    assert_eq!(exit, Exit::Restart);
    assert!(rig.holds(0) == source());
    assert!(rig.holds(1).iter().all(|byte| *byte == 0x5A));
    assert_eq!(rig.computer.opened, ["/dev/sda"]);
    let results = rig.server.results.lock().unwrap();
    assert_eq!(results.len(), 1);
    assert_eq!(results[0].disk.serial, "FIRST-1111");
    assert!(matches!(
        results[0].outcome,
        hangar_backup_protocol::disk::RescueOutcome::Restored { .. }
    ));
    let all = script.all();
    assert!(!all.contains("STICK-5555"), "the stick is not listed");
    assert!(all.contains("nicht lesbar (defekt?): 33.5 MB  Model sdf"));
    assert!(all.contains("wird benutzt: 33.5 MB  Model sdc"));
    assert!(all.contains("zu klein für dieses Backup: 4.1 MB  Model sdd"));
    assert!(all.contains("Whole disk[2J"), "cleaned, not obeyed");
    assert!(!all.contains(['\x1b', '\u{202e}', '\u{200b}']));
    assert!(state::load(&rig.config().state).is_none());
}

#[test]
fn a_server_with_another_certificate_never_gets_the_code() {
    let mut rig = Rig::new("rescue-certificate");
    let other = RescueKey::new([7; 10], Some(&Fingerprint([1; 32]))).code();
    let public = RescueKey::new([7; 10], None).code();
    let mut script = rig
        .begun(Script::default())
        .when("Your Hangar Backup server", typed(&rig.address))
        .when("Code for the boot stick", typed(&other))
        // Back at the address, which is still typed.
        .when("This is NOT the server", enter())
        .when("Code for the boot stick", {
            let mut keys = vec![Key::Backspace; 40];
            // A code without a fingerprint trusts only the system's certificates.
            keys.extend(typed(&public));
            keys
        })
        .when("is not trusted", vec![Key::Escape])
        .act("Network", || panic!("enough"));
    let ended = catch_unwind(AssertUnwindSafe(|| rig.run(&mut script)));
    assert!(ended.is_err());
    assert_eq!(rig.server.posted_code(), 0);
    assert!(rig.server.requests.lock().unwrap().is_empty());
}

#[test]
fn a_lost_connection_is_waited_for() {
    let mut rig = Rig::new("rescue-break");
    rig.server.break_after.store(12, Ordering::SeqCst);
    let server = rig.server.clone();
    let script = rig.signed_in(Script::default());
    let mut script = rig
        .chosen(script)
        .act("connection to the server is gone", move || {
            server.down.store(false, Ordering::SeqCst);
        })
        .when("Done. The disk was written", enter());
    rig.run(&mut script);
    assert!(rig.holds(0) == source());
}

#[test]
fn a_session_that_ends_asks_for_a_new_code_and_goes_on() {
    let mut rig = Rig::new("rescue-revoked");
    rig.server.break_after.store(12, Ordering::SeqCst);
    rig.server.revoke_instead.store(true, Ordering::SeqCst);
    let code = rig.code();
    let script = rig.signed_in(Script::default());
    let mut script = rig
        .chosen(script)
        .when("The access of this stick is over", typed(&code))
        // Straight back to the disk, confirmed once more.
        .when("Check and confirm", typed("1111"))
        .when("Done. The disk was written", vec![Key::Down, Key::Enter]);
    let exit = rig.run(&mut script);
    assert_eq!(exit, Exit::PowerOff);
    assert!(rig.holds(0) == source());
}

#[test]
fn after_a_restart_of_the_program_the_session_goes_on_where_it_was() {
    let mut rig = Rig::new("rescue-restart");
    rig.server.break_after.store(14, Ordering::SeqCst);
    let script = rig.signed_in(Script::default());
    let mut script = rig
        .chosen(script)
        .act("connection to the server is gone", || panic!("crashed"));
    let ended = catch_unwind(AssertUnwindSafe(|| rig.run(&mut script)));
    assert!(ended.is_err());
    let state = rig.config().state;
    let saved = state::load(&state).expect("the session is kept");
    let job = saved.job.expect("with the restore");
    assert_eq!(job.disk.serial, "FIRST-1111");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = std::fs::metadata(&state).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
    // Not startable as it is.
    assert!(rig.holds(0)[..512].iter().all(|byte| *byte == 0));

    rig.server.down.store(false, Ordering::SeqCst);
    rig.server.break_after.store(0, Ordering::SeqCst);
    let mut script = rig
        .begun(Script::default())
        .when("still has access to the backups of Office PC", enter())
        .when("Check and confirm", typed("1111"))
        .when(
            "Done. The disk was written",
            vec![Key::Down, Key::Down, Key::Enter],
        );
    let exit = rig.run(&mut script);
    assert_eq!(exit, Exit::Again);
    assert!(rig.holds(0) == source());
    assert_eq!(rig.server.posted_code(), 1, "no second code was needed");
}

#[test]
fn cancelling_is_asked_about_and_leaves_no_partition_table() {
    let mut rig = Rig::new("rescue-cancel");
    // Cancelled while it waits for the server, with a part of the disk written.
    rig.server.break_after.store(14, Ordering::SeqCst);
    let server = rig.server.clone();
    let script = rig.signed_in(Script::default());
    let mut script = rig
        .chosen(script)
        .when("connection to the server is gone", vec![Key::Escape])
        .act("will NOT start", move || {
            server.down.store(false, Ordering::SeqCst)
        })
        .when("will NOT start", vec![Key::Down, Key::Enter])
        .when("Cancelled. The disk is NOT complete", enter());
    rig.run(&mut script);
    assert!(rig.holds(0)[..512].iter().all(|byte| *byte == 0));
    assert!(matches!(
        rig.server.results.lock().unwrap()[0].outcome,
        hangar_backup_protocol::disk::RescueOutcome::Failed { .. }
    ));
}

#[test]
fn no_disk_is_offered_when_the_stick_cannot_be_told() {
    let mut rig = Rig::new("rescue-medium");
    rig.computer.never = None;
    let mut script = rig
        .signed_in(Script::default())
        .when("Backups of Office PC", vec![Key::Down, Key::Enter])
        .when("no disk is offered", vec![Key::Escape])
        .act("Backups of Office PC", || panic!("enough"));
    assert!(catch_unwind(AssertUnwindSafe(|| rig.run(&mut script))).is_err());
    assert!(!script.all().contains("Model sda"));
}

#[test]
fn the_confirmation_fits_the_screen_in_every_language() {
    for (language, name) in LANGUAGES.iter().enumerate() {
        let mut rig = Rig::new("rescue-languages");
        let mut down = vec![Key::Down; language];
        down.push(Key::Enter);
        let mut script = Script::default()
            .when("Language", down)
            .when(T::Keyboard.of(language), enter())
            .when(T::Network.of(language), enter())
            .when(T::ServerTitle.of(language), typed(&rig.address))
            .when(T::CodeTitle.of(language), typed(&rig.code()))
            .when("Office PC", vec![Key::Down, Key::Enter])
            .when(T::DiskTitle.of(language), enter())
            .act(T::ConfirmTitle.of(language), || panic!("there"));
        assert!(catch_unwind(AssertUnwindSafe(|| rig.run(&mut script))).is_err());
        let screen = &script.screen;
        for part in ["FIRST-1111", ": 1111", "> _", "... 5"] {
            assert!(screen.contains(part), "{}: {part}: {screen}", name);
        }
        assert!(screen.contains(T::AllLost.of(language)), "{screen}");
    }
}

#[test]
fn every_path_the_stick_names_is_never_a_target() {
    let never =
        parse_never("/dev/sda\tstick\n/dev/sdb\tunreadable\n/dev/sdc\tsomething new\n/dev/sr0\n");
    let got: Vec<_> = never
        .iter()
        .map(|never| (never.path.as_str(), never.unreadable))
        .collect();
    assert_eq!(
        got,
        [
            ("/dev/sda", false),
            ("/dev/sdb", true),
            ("/dev/sdc", true),
            ("/dev/sr0", false)
        ]
    );
}

/// The same program against the real server. The image of a whole disk is sent over the agent's
/// own routes, as a backup does it, since a test has no disk to back up.
#[test]
fn the_real_server_gives_the_stick_the_image_of_a_disk() {
    use hangar_backup_protocol::agent::{EnrollRequest, FinishRun, StartRun};
    use hangar_backup_protocol::image::{Block, ImagePage, ImagePart};
    use hangar_backup_protocol::{
        BackupKind, ImageSettings, JobSettings, Method, Retention, RunState, Trigger,
    };
    use hangar_backup_server::person::Person;

    let folder = TempDir::new("rescue-real");
    let root = folder.path().to_owned();
    let runtime = Runtime::new().unwrap();
    let (app, address, stop) = runtime.block_on(async {
        let config = hangar_backup_server::config::Config {
            address: "127.0.0.1:0".parse().unwrap(),
            data: root.join("server/data"),
            config: root.join("server/config"),
            tls: true,
            public_url: None,
            agents: None,
            trusted_proxies: Default::default(),
        };
        let store = hangar_backup_server::store::Store::open(&config.data, &config.config)
            .await
            .unwrap();
        let identity = hangar_backup_server::tls::Identity::load_or_make(&config.config).unwrap();
        let listener = tokio::net::TcpListener::bind(config.address).await.unwrap();
        let address = listener.local_addr().unwrap();
        let mut app = hangar_backup_server::app::App::new(store, &config, Some(&identity))
            .await
            .unwrap();
        app.poll_hold = Duration::from_secs(1);
        let app = Arc::new(app);
        let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
        let tls = identity.server_config().unwrap();
        let served = app.clone();
        tokio::spawn(async move {
            hangar_backup_server::serve::serve(served, listener, Some(tls), async {
                let _ = stopped.await;
            })
            .await;
        });
        (app, address, stop)
    });

    let code = runtime.block_on(async {
        let server = format!("https://{address}");
        let (invite, _) = app.devices.invite(now_ms()).await.unwrap();
        let request = EnrollRequest {
            code: invite.to_string(),
            name: "Office PC".into(),
            platform: crate::platform(),
            os_version: "test".into(),
            agent_version: hangar_backup_protocol::VERSION.into(),
        };
        let api = |token| {
            crate::api::Api::new(&server, app.fingerprint, token, Timing::default()).unwrap()
        };
        let enrolled = api(None).enroll(&request).await.unwrap();
        let api = api(Some(enrolled.token));
        // With it the server learns that this computer knows whole disks.
        api.poll(0, &[]).await.unwrap();
        let bytes = source();
        let job = JobSettings {
            name: "Whole disk".into(),
            enabled: true,
            method: Method::Incremental,
            paths: Vec::new(),
            excludes: Vec::new(),
            schedules: Vec::new(),
            retention: Retention::default(),
            image: Some(ImageSettings {
                source: "/dev/sda".into(),
                disk: Some(DiskId {
                    serial: "SOURCE".into(),
                    bytes: bytes.len() as u64,
                }),
            }),
            hooks: None,
            on_connect: None,
        };
        let job = app.jobs.create(enrolled.device_id, job).await.unwrap().id;
        app.commands
            .order_run(job, BackupKind::Full, now_ms())
            .await
            .unwrap();
        let control = crate::control::Control::idle();
        let start = StartRun {
            job_id: job,
            kind: BackupKind::Full,
            trigger: Trigger::Manual,
            after: None,
        };
        let run = api.start_run(&start, &control).await.unwrap().run_id;
        let mut blocks = Vec::new();
        for data in bytes.chunks(MIB) {
            let block = Block::of(data);
            if let Block::Chunk(id) = block {
                api.put_chunk(run, id, Bytes::copy_from_slice(data), &control)
                    .await
                    .unwrap();
            }
            blocks.push(block);
        }
        // With the sector size of the disk, which a disk is only written with.
        let page = ImagePage {
            page: 0,
            parts: vec![ImagePart {
                len: bytes.len() as u64,
                sector: Some(512),
            }],
            first: 0,
            blocks,
        };
        api.put_image_page(run, &page, &control).await.unwrap();
        let stats = hangar_backup_protocol::RunStats {
            files: 1,
            bytes: bytes.len() as u64,
            ..Default::default()
        };
        let finish = FinishRun {
            state: RunState::Succeeded,
            pages: 1,
            stats,
            warnings: Vec::new(),
            message: None,
            reason: None,
        };
        api.finish(run, &finish, None, &control).await.unwrap();
        let fingerprint = app.fingerprint;
        let admin = &app.admin;
        let password = "a long password for the test";
        let setup_code = admin.setup_code().unwrap();
        let token = admin
            .set_up(&setup_code, password.to_owned().into(), now_ms())
            .await
            .unwrap();
        let session = admin.session(&token, now_ms()).await.unwrap();
        let claim = admin.claim_of(Person::Admin).await.unwrap();
        let confirmed = admin
            .confirm_again(session, claim, password.to_owned().into(), None, now_ms())
            .await
            .unwrap();
        let code = app.rescue.make_code(
            &app.commands,
            &confirmed,
            enrolled.device_id,
            fingerprint.as_ref(),
            now_ms(),
        );
        code.await.unwrap().code
    });

    let mut computer = computer();
    let config = Config {
        state: root.join("run/session.json"),
        timing: Timing::default(),
        bulk: Timing::default(),
        patience: Duration::from_secs(10),
    };
    let mut script = Script::default()
        .when("Language", enter())
        .when("Keyboard", enter())
        .when("Network", enter())
        .when("Your Hangar Backup server", typed(&address.to_string()))
        .when("Code for the boot stick", typed(&code))
        .when("Backups of Office PC", enter())
        .when("Disk to write to", vec![Key::Down, Key::Enter])
        .when("Check and confirm", typed("2222"))
        .when("Done. The disk was written", enter());
    flow::run(
        &mut script,
        &mut computer,
        &config,
        runtime.handle().clone(),
    );
    assert!(script.steps.is_empty());

    // The larger disk: the same table, moved to its end, and everything between as it was.
    let written = computer.disks[1].1.borrow().bytes.clone();
    let source = source();
    let data = 1024 * 1024..23 * 1024 * 1024;
    assert!(written[data.clone()] == source[data]);
    assert_eq!(&written[written.len() - 512..][..8], b"EFI PART");
    let restores = runtime
        .block_on(app.commands.restores(Person::Admin))
        .unwrap();
    assert_eq!(restores.len(), 1);
    assert!(restores[0].rescue);
    assert_eq!(restores[0].state, RunState::Succeeded);
    let _ = stop.send(());
}

fn now_ms() -> i64 {
    let since = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    i64::try_from(since.unwrap().as_millis()).unwrap()
}

#[test]
fn a_cancel_in_the_last_check_leaves_no_partition_table() {
    let mut rig = Rig::new("rescue-last-check");
    // As large as the image: its start is read back after the table was written.
    let script = rig.signed_in(Script::default());
    let mut script = rig
        .chosen(script)
        .when("Checking", Vec::new())
        .when("Writing", Vec::new())
        .when("Checking", vec![Key::Escape])
        .when("will NOT start", vec![Key::Down, Key::Enter])
        .when("Cancelled. The disk is NOT complete", enter());
    rig.run(&mut script);
    assert!(rig.holds(0)[..1024].iter().all(|byte| *byte == 0));
}

#[test]
fn a_disk_whose_start_cannot_be_erased_is_said_to_look_startable() {
    let mut rig = Rig::new("rescue-unwiped");
    rig.computer.dies = true;
    let script = rig.signed_in(Script::default());
    let mut script = rig.chosen(script).when("may look startable", enter());
    let exit = rig.run(&mut script);
    // Not restarted by the key that is at hand.
    assert_eq!(exit, Exit::Again);
    assert!(script.screen.contains("Do not start from it"));
}

#[test]
fn what_was_typed_ahead_answers_nothing() {
    let mut rig = Rig::new("rescue-ahead");
    let script = rig.signed_in(Script::default());
    let mut ahead = vec![Key::Enter];
    ahead.extend(typed("1111"));
    let mut script = script
        .when("Backups of Office PC", vec![Key::Down, Key::Enter])
        // The confirmation is already typed while the disk is still being chosen.
        .when("Disk to write to", Vec::new());
    let early = rig.server.ahead.clone();
    script = script
        .act("Disk to write to", move || {
            early.lock().unwrap().extend(ahead.clone());
        })
        .when("Check and confirm", typed("1111"))
        // The server sent an Enter along with its answer to the result.
        .when("Done. The disk was written", vec![Key::Down, Key::Enter]);
    assert_eq!(rig.run(&mut script), Exit::PowerOff);
    assert!(rig.server.was_left(), "the session is given up");
}

#[test]
fn a_confirmation_that_fits_two_disks_asks_for_more() {
    let disks = |serials: [&str; 2]| {
        let a = disk("sda", serials[0], MIB).0;
        let b = disk("sdb", serials[1], 2 * MIB).0;
        [a, b]
    };
    let wanted = |serials| {
        let listed = disks(serials);
        flow::confirmation(&listed[0], &listed)
    };
    assert_eq!(wanted(["AB-12345", "CD-99999"]), ("2345".into(), false));
    assert_eq!(wanted(["X7-0001", "Y8-0001"]), ("70001".into(), false));
    assert_eq!(
        wanted(["DOCK-0001", "DOCK-0001"]),
        ("0001 sda".into(), true)
    );
    assert_eq!(wanted(["0001", "AB0001"]), ("0001 sda".into(), true));
    assert_eq!(wanted(["---", "CD-99999"]), ("sda".into(), true));

    let mut rig = Rig::new("rescue-twins");
    rig.computer.disks[0].0.id.serial = "DOCK-0001".into();
    rig.computer.disks[1].0.id.serial = "DOCK-0001".into();
    let script = rig.signed_in(Script::default());
    let mut script = script
        .when("Backups of Office PC", vec![Key::Down, Key::Enter])
        .when("Disk to write to", vec![Key::Down, Key::Enter])
        .when("To confirm, type: 0001 sdb", typed("0001"))
        .when("does not match", typed("0001  SDB"))
        .when("Done. The disk was written", enter());
    rig.run(&mut script);
    assert_eq!(rig.computer.opened, ["/dev/sdb"]);
}

#[test]
fn a_path_that_is_excluded_but_not_listed_means_no_disk_is_offered() {
    let mut rig = Rig::new("rescue-unlisted");
    rig.computer.never = Some(parse_never("/dev/sdz\tstick\n"));
    let mut script = rig
        .signed_in(Script::default())
        .when("Backups of Office PC", vec![Key::Down, Key::Enter])
        .when("no disk is offered", vec![Key::Escape])
        .act("Backups of Office PC", || panic!("enough"));
    assert!(catch_unwind(AssertUnwindSafe(|| rig.run(&mut script))).is_err());
    assert!(!script.all().contains("Model sda"));

    // The drive the stick was written to as a disc is never listed.
    let mut rig = Rig::new("rescue-disc");
    rig.computer.never = Some(parse_never("/dev/sr0\tstick\n"));
    let script = rig.signed_in(Script::default());
    let mut script = script
        .when("Backups of Office PC", vec![Key::Down, Key::Enter])
        .act("Model sda", || panic!("offered"));
    assert!(catch_unwind(AssertUnwindSafe(|| rig.run(&mut script))).is_err());
    assert!(script.screen.contains("Model sda"));
}

#[test]
fn a_cancel_before_the_first_write_says_that_the_disk_is_as_it_was() {
    let mut rig = Rig::new("rescue-early");
    let before = rig.holds(0);
    // The line goes with the first chunk, which is asked for to look at the table.
    rig.server.break_after.store(1, Ordering::SeqCst);
    let server = rig.server.clone();
    let script = rig.signed_in(Script::default());
    let mut script = rig
        .chosen(script)
        .when("connection to the server is gone", vec![Key::Escape])
        .act("will NOT start", move || {
            server.down.store(false, Ordering::SeqCst)
        })
        .when("will NOT start", vec![Key::Down, Key::Enter])
        .when("Nothing was written", enter());
    rig.run(&mut script);
    assert!(rig.holds(0) == before);
}

#[test]
fn leaving_is_asked_about_and_names_the_disk_that_will_not_start() {
    let mut rig = Rig::new("rescue-leave");
    rig.server.break_after.store(14, Ordering::SeqCst);
    let script = rig.signed_in(Script::default());
    let mut script = rig
        .chosen(script)
        .act("connection to the server is gone", || panic!("crashed"));
    assert!(catch_unwind(AssertUnwindSafe(|| rig.run(&mut script))).is_err());
    rig.server.down.store(false, Ordering::SeqCst);
    rig.server.break_after.store(0, Ordering::SeqCst);

    let mut script = rig
        .begun(Script::default())
        .when("still has access", vec![Key::Down, Key::Enter])
        // Staying is what is chosen.
        .when("FIRST-1111 is NOT complete", enter())
        .when("still has access", vec![Key::Down, Key::Enter])
        .when("Start over?", vec![Key::Down, Key::Enter])
        .act("Your Hangar Backup server", || panic!("enough"));
    assert!(catch_unwind(AssertUnwindSafe(|| rig.run(&mut script))).is_err());
    assert!(rig.server.was_left());
    assert!(state::load(&rig.config().state).is_none());
    assert!(matches!(
        rig.server.results.lock().unwrap()[0].outcome,
        hangar_backup_protocol::disk::RescueOutcome::Failed { .. }
    ));
}

#[test]
fn leaving_the_list_of_backups_is_asked_about() {
    let mut rig = Rig::new("rescue-back");
    let script = rig.signed_in(Script::default());
    let mut script = script
        .when("Backups of Office PC", vec![Key::Escape])
        .when("Start over?", vec![Key::Escape])
        .act("Backups of Office PC", || panic!("kept"));
    assert!(catch_unwind(AssertUnwindSafe(|| rig.run(&mut script))).is_err());
    assert!(script.steps.is_empty());
    assert!(!rig.server.was_left());
}

#[test]
fn a_disk_with_another_sector_size_cannot_be_chosen() {
    let mut rig = Rig::new("rescue-sector");
    *rig.server.sector.lock().unwrap() = Some(4096);
    let mut script = rig
        .signed_in(Script::default())
        .when("Backups of Office PC", vec![Key::Down, Key::Enter])
        .when("Disk to write to", enter())
        .act("Disk to write to", || panic!("still here"));
    assert!(catch_unwind(AssertUnwindSafe(|| rig.run(&mut script))).is_err());
    assert!(
        script.screen.contains("other sector size"),
        "{}",
        script.screen
    );
}

#[test]
fn a_fixed_address_asks_for_the_card_and_waits_for_no_gateway() {
    let mut rig = Rig::new("rescue-cards");
    rig.computer.cards = vec![card("enp1s0", "10.0.0.5/24"), card("enp2s0", "10.0.0.6/24")];
    let mut script = Script::default()
        .when("Language", enter())
        .when("Keyboard", enter())
        .when("Network", vec![Key::Down, Key::Enter])
        .when("enp2s0", vec![Key::Down, Key::Enter])
        .when("Address", typed("10.0.0.6/24"))
        .when("Gateway", enter())
        .when("Name server", enter())
        .act("Go on", || panic!("set"));
    assert!(catch_unwind(AssertUnwindSafe(|| rig.run(&mut script))).is_err());
    assert_eq!(rig.computer.network, ["enp2s0 10.0.0.6/24 -"]);
}
