//! The connection breaks off while a restore loads: the agent goes on once it is back, or says
//! that it could not. No file stands half written under its name, whatever happens.

mod support;

use std::fs;
use std::net::SocketAddr;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use hangar_backup_protocol::admin::RestoreRequest;
use hangar_backup_protocol::agent::{CommandResult, Existing, RestoreTarget};
use hangar_backup_protocol::Invite;
use support::real::*;
use support::{settings, Agent, TempDir};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};

/// What the line between the agent and the server does.
#[derive(Default)]
struct Line {
    /// So many connections are still cut off, each after [`CUT_AFTER`] bytes from the server.
    cuts: AtomicU32,
    /// Nothing gets through any more once the server has sent this many bytes; 0: never.
    dead_after: AtomicU64,
    sent: AtomicU64,
    dead: AtomicBool,
}

const CUT_AFTER: u64 = 400_000;

/// Passes bytes between the agent and the server and breaks off as [`Line`] says.
async fn line_to(server: SocketAddr) -> (SocketAddr, Arc<Line>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let line = Arc::new(Line::default());
    let shared = line.clone();
    tokio::spawn(async move {
        while let Ok((agent, _)) = listener.accept().await {
            let line = shared.clone();
            if line.dead.load(Ordering::SeqCst) {
                continue;
            }
            tokio::spawn(async move {
                let Ok(upstream) = TcpStream::connect(server).await else {
                    return;
                };
                let (mut from_agent, mut to_agent) = agent.into_split();
                let (mut from_server, mut to_server) = upstream.into_split();
                let up = tokio::io::copy(&mut from_agent, &mut to_server);
                let down = async {
                    let mut buffer = vec![0; 16 * 1024];
                    let mut here = 0;
                    loop {
                        let Ok(read @ 1..) = from_server.read(&mut buffer).await else {
                            return;
                        };
                        here += read as u64;
                        let all = line.sent.fetch_add(read as u64, Ordering::SeqCst);
                        let limit = line.dead_after.load(Ordering::SeqCst);
                        if limit > 0 && all >= limit {
                            line.dead.store(true, Ordering::SeqCst);
                        }
                        if line.dead.load(Ordering::SeqCst) {
                            return;
                        }
                        let left = line.cuts.load(Ordering::SeqCst);
                        if here > CUT_AFTER
                            && left > 0
                            && line
                                .cuts
                                .compare_exchange(
                                    left,
                                    left - 1,
                                    Ordering::SeqCst,
                                    Ordering::SeqCst,
                                )
                                .is_ok()
                        {
                            let _ = to_agent.write_all(&buffer[..read / 2]).await;
                            return;
                        }
                        if to_agent.write_all(&buffer[..read]).await.is_err() {
                            return;
                        }
                    }
                };
                // Either end closing drops both halves.
                tokio::select! {
                    _ = up => {}
                    () = down => {}
                }
            });
        }
    });
    (address, line)
}

/// Every file below `folder` that has its real name is the whole file.
fn only_whole_files(source: &Path, folder: &Path) {
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        let name = entry.file_name();
        if name.to_string_lossy().starts_with(".hangar-backup-restore") {
            continue;
        }
        let restored = fs::read(entry.path()).unwrap();
        assert!(
            restored == fs::read(source.join(&name)).unwrap(),
            "{name:?} is half written under its name"
        );
    }
}

async fn restore_over(test: &str, break_off: impl FnOnce(&Line)) -> (CommandResult, bool) {
    let dir = TempDir::new(test);
    let source = dir.path().join("source");
    for n in 0..6 {
        write(&source.join(format!("{n}.bin")), &noise(3_000_000, n + 1));
    }
    let server = Server::start(dir.path(), "127.0.0.1:0").await;
    let (address, line) = line_to(server.address).await;
    let (code, _) = server.app.devices.invite(now_ms()).await.unwrap();
    let invite = Invite {
        address: format!("https://{address}"),
        code: code.to_string(),
        fingerprint: server.app.fingerprint,
    };
    let agent_settings = settings(&dir.path().join("agent"));
    hangar_backup_agent::connect(&agent_settings, &invite.to_string(), Some("Test"), false)
        .await
        .unwrap();
    let agent = Agent::start(settings(&dir.path().join("agent")));
    let path = dir.protocol("source");
    let job = server.job(vec![path.clone()], Vec::new()).await;
    let snapshot = server.back_up(job).await;

    line.sent.store(0, Ordering::SeqCst);
    break_off(&line);
    let target = dir.path().join("target");
    let request = RestoreRequest {
        device_id: None,
        paths: vec![path.clone()],
        target: RestoreTarget::Folder {
            path: dir.protocol("target"),
        },
        existing: Existing::Keep,
        copy_label: None,
        offset_minutes: 0,
    };
    // Where below the target the files land: the whole path, a drive's colon left out.
    let restored = path.split('/').fold(target.clone(), |at, name| {
        at.join(name.trim_end_matches(':'))
    });
    let command = server.order_restore(snapshot, request).await;
    let mut was_dead = false;
    for _ in 0..400 {
        if line.dead.load(Ordering::SeqCst) {
            was_dead = true;
            // Longer than the agent asks again for one thing.
            tokio::time::sleep(Duration::from_secs(14)).await;
            only_whole_files(&source, &restored);
            line.dead_after.store(0, Ordering::SeqCst);
            line.dead.store(false, Ordering::SeqCst);
            break;
        }
        if server
            .app
            .commands
            .status(command)
            .await
            .unwrap()
            .result
            .is_some()
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let answer = server.answer(command).await;
    eprintln!("MEASURED {test}: {answer:?}");
    only_whole_files(&source, &restored);
    if matches!(answer, CommandResult::Restored { failed: 0, .. }) {
        let files = fs::read_dir(&restored).unwrap().count();
        assert_eq!(files, 6, "a success that lacks files");
    }
    let cut = line.cuts.load(Ordering::SeqCst) == 0;
    agent.stop().await.unwrap();
    server.stop().await;
    (answer, cut && !was_dead || was_dead)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_restore_goes_on_after_connections_that_broke_off_in_the_middle() {
    let (answer, broke) = restore_over("cut-some", |line| {
        line.cuts.store(5, Ordering::SeqCst);
    })
    .await;
    assert!(broke, "nothing was cut off");
    assert!(
        matches!(answer, CommandResult::Restored { failed: 0, .. }),
        "{answer:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_restore_over_a_line_that_stays_gone_is_no_success() {
    let (answer, broke) = restore_over("cut-dead", |line| {
        line.dead_after.store(5_000_000, Ordering::SeqCst);
    })
    .await;
    assert!(broke, "the line never broke");
    match answer {
        CommandResult::Failed { .. } => {}
        CommandResult::Restored { failed, .. } => assert!(failed > 0, "a success all the same"),
        other => panic!("{other:?}"),
    }
}
