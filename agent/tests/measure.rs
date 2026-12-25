//! Measurements for a release, not checks: the agent against the real server in one process, on
//! synthetic trees below `tests/.tmp/`. Every figure is printed; the assertions only say that the
//! backup came back as it went (a backup counts only when it restores).
//!
//! ```sh
//! cargo test --release -p hangar-backup-agent --test measure -- --ignored --nocapture --exact many_small_files
//! cargo test --release -p hangar-backup-agent --test measure -- --ignored --nocapture --exact large_files_and_a_copy
//! ```
//!
//! `HANGAR_MEASURE_FILES` (100,000 by default) sets the number of small files and
//! `HANGAR_MEASURE_MIB` (2048 by default) the size of the large ones. Run the two tests in
//! separate processes: the memory peaks are those of the whole process (server, agent and test).

use std::fs;
use std::io::{Read, Write};
use std::path::Path;
use std::time::{Duration, Instant};

use hangar_backup_agent::{Settings, Timing};
use hangar_backup_protocol::admin::RestoreRequest;
use hangar_backup_protocol::agent::{CommandResult, Existing, RestoreTarget};
use hangar_backup_protocol::{BackupKind, Method, RunState};

mod support;
use support::real::*;
use support::{Agent, TempDir};

/// The production timing, except that a file counts as settled after five seconds and not a
/// minute, so a test does not wait for it.
fn settings(dir: &Path) -> Settings {
    Settings {
        timing: Timing {
            settle: Duration::from_secs(5),
            poll_min_gap: Duration::from_millis(50),
            ..Timing::default()
        },
        ..Settings::new(dir.to_owned())
    }
}

fn number(name: &str, default: u64) -> u64 {
    std::env::var(name)
        .ok()
        .and_then(|text| text.parse().ok())
        .unwrap_or(default)
}

/// Fills `buffer` with bytes that neither compress nor repeat.
fn fill(buffer: &mut [u8], state: &mut u64) {
    for word in buffer.chunks_mut(8) {
        *state ^= *state << 13;
        *state ^= *state >> 7;
        *state ^= *state << 17;
        let bytes = state.wrapping_mul(0x2545_F491_4F6C_DD1D).to_le_bytes();
        word.copy_from_slice(&bytes[..word.len()]);
    }
}

fn write_noise(path: &Path, len: u64, seed: u64) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut file = fs::File::create(path).unwrap();
    let mut state = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    let mut buffer = vec![0u8; 1 << 20];
    let mut left = len;
    while left > 0 {
        let size = usize::try_from(left.min(buffer.len() as u64)).unwrap();
        fill(&mut buffer[..size], &mut state);
        file.write_all(&buffer[..size]).unwrap();
        left -= size as u64;
    }
}

/// Peak and current working set of this process in bytes, as the system reports them.
fn memory() -> (u64, u64) {
    #[cfg(windows)]
    {
        let script = format!(
            "$p = Get-Process -Id {}; \"$($p.PeakWorkingSet64) $($p.WorkingSet64)\"",
            std::process::id()
        );
        let out = std::process::Command::new("powershell")
            .args(["-NoProfile", "-NonInteractive", "-Command", &script])
            .output()
            .unwrap();
        let text = String::from_utf8(out.stdout).unwrap();
        let mut parts = text.split_whitespace().map(|n| n.parse::<u64>().unwrap());
        (parts.next().unwrap(), parts.next().unwrap())
    }
    #[cfg(not(windows))]
    {
        let text = fs::read_to_string("/proc/self/status").unwrap();
        let kib = |key: &str| -> u64 {
            let line = text.lines().find(|line| line.starts_with(key)).unwrap();
            line.split_whitespace()
                .nth(1)
                .unwrap()
                .parse::<u64>()
                .unwrap()
                * 1024
        };
        (kib("VmHWM:"), kib("VmRSS:"))
    }
}

fn mib(bytes: u64) -> f64 {
    bytes as f64 / (1024.0 * 1024.0)
}

fn report_memory(when: &str) {
    let (peak, now) = memory();
    println!(
        "  memory after {when}: peak {:.0} MiB, now {:.0} MiB (whole process)",
        mib(peak),
        mib(now)
    );
}

fn size_of_tree(path: &Path) -> u64 {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return 0;
    };
    if !meta.is_dir() {
        return meta.len();
    }
    fs::read_dir(path)
        .unwrap()
        .map(|entry| size_of_tree(&entry.unwrap().path()))
        .sum()
}

/// What the server keeps, by folder.
fn report_server(root: &Path, when: &str) -> u64 {
    let data = root.join("server/data");
    let total = size_of_tree(&data);
    let mut parts = Vec::new();
    for entry in fs::read_dir(&data).unwrap() {
        let entry = entry.unwrap();
        parts.push(format!(
            "{} {:.1} MiB",
            entry.file_name().to_string_lossy(),
            mib(size_of_tree(&entry.path()))
        ));
    }
    println!(
        "  server data {when}: {:.1} MiB ({})",
        mib(total),
        parts.join(", ")
    );
    total
}

/// The run number `count` once it has ended, and the time it took from the order.
async fn run_of(
    server: &Server,
    job: i64,
    kind: BackupKind,
    count: usize,
) -> (hangar_backup_protocol::admin::Run, Duration) {
    let started = Instant::now();
    server.order_kind(job, kind).await;
    loop {
        let runs = server.app.jobs.runs(Default::default()).await.unwrap();
        if runs.len() == count && runs.iter().all(|run| run.state != RunState::Running) {
            return (runs[0].clone(), started.elapsed());
        }
        assert!(
            started.elapsed() < Duration::from_secs(4 * 3600),
            "too long"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

fn describe(what: &str, run: &hangar_backup_protocol::admin::Run, took: Duration) {
    let secs = took.as_secs_f64();
    let stats = &run.stats;
    println!(
        "{what}: {:?}, {secs:.1} s; files {} folders {} bytes {:.0} MiB; read {} files {:.0} MiB; \
         uploaded {:.0} MiB; skipped {}; {:.0} files/s, {:.1} MiB/s of the snapshot",
        run.state,
        stats.files,
        stats.folders,
        mib(stats.bytes),
        stats.files_read,
        mib(stats.bytes_read),
        mib(stats.bytes_uploaded),
        stats.files_skipped,
        stats.files as f64 / secs,
        mib(stats.bytes) / secs,
    );
}

/// Size and load time of the list of a snapshot, page by page as an incremental run reads it.
async fn the_list(server: &Server, snapshot: i64) {
    let started = Instant::now();
    let (mut pages, mut entries, mut json) = (0u32, 0usize, 0usize);
    while let Some(page) = server.app.store.page(snapshot, pages).await.unwrap() {
        entries += page.len();
        json += serde_json::to_vec(&page).unwrap().len();
        pages += 1;
    }
    println!(
        "  list of snapshot {snapshot}: {pages} pages, {entries} entries, {:.1} MiB as JSON \
         ({:.0} bytes an entry), loaded in {:.2} s",
        mib(json as u64),
        json as f64 / entries.max(1) as f64,
        started.elapsed().as_secs_f64()
    );
}

/// Names, contents and times of two trees, compared one file after the other.
fn assert_same_tree(original: &Path, restored: &Path) -> (u64, u64) {
    let (mut files, mut folders) = (0, 0);
    let mut buffers = (vec![0u8; 1 << 20], vec![0u8; 1 << 20]);
    let mut stack = vec![(original.to_owned(), restored.to_owned())];
    while let Some((left, right)) = stack.pop() {
        let names = |path: &Path| {
            let mut names: Vec<_> = fs::read_dir(path)
                .unwrap()
                .map(|entry| entry.unwrap().file_name())
                .collect();
            names.sort();
            names
        };
        let listed = names(&left);
        assert_eq!(listed, names(&right), "names in {left:?}");
        folders += 1;
        for name in listed {
            let (a, b) = (left.join(&name), right.join(&name));
            let (meta_a, meta_b) = (fs::metadata(&a).unwrap(), fs::metadata(&b).unwrap());
            if meta_a.is_dir() {
                assert!(meta_b.is_dir(), "{b:?} is no folder");
                stack.push((a, b));
                continue;
            }
            assert_eq!(meta_a.len(), meta_b.len(), "size of {b:?}");
            assert_eq!(
                meta_a.modified().unwrap(),
                meta_b.modified().unwrap(),
                "time of {b:?}"
            );
            let (mut fa, mut fb) = (fs::File::open(&a).unwrap(), fs::File::open(&b).unwrap());
            loop {
                let n = fa.read(&mut buffers.0).unwrap();
                if n == 0 {
                    break;
                }
                fb.read_exact(&mut buffers.1[..n]).unwrap();
                assert!(buffers.0[..n] == buffers.1[..n], "content of {b:?}");
            }
            files += 1;
        }
    }
    (files, folders)
}

async fn restore(
    server: &Server,
    dir: &TempDir,
    snapshot: i64,
    source: &str,
    target: &str,
) -> Duration {
    let request = RestoreRequest {
        device_id: None,
        paths: vec![dir.protocol(source)],
        target: RestoreTarget::Folder {
            path: dir.protocol(target),
        },
        existing: Existing::Overwrite,
        copy_label: None,
        offset_minutes: 0,
    };
    let started = Instant::now();
    let command = server.order_restore(snapshot, request).await;
    let result = loop {
        if let Some(result) = server.app.commands.status(command).await.unwrap().result {
            break result;
        }
        assert!(
            started.elapsed() < Duration::from_secs(4 * 3600),
            "too long"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    };
    let took = started.elapsed();
    match result {
        CommandResult::Restored {
            files,
            kept,
            failed,
            warnings,
            ..
        } => println!(
            "restore: {:.1} s; {files} files, kept {kept}, failed {failed}, {} warnings",
            took.as_secs_f64(),
            warnings.len()
        ),
        other => panic!("{other:?}"),
    }
    took
}

/// Where a path of the test comes back below a folder.
fn below(dir: &TempDir, folder: &str, path: &str) -> std::path::PathBuf {
    let path = dir.protocol(path).replacen(':', "", 1);
    dir.path().join(folder).join(path.trim_start_matches('/'))
}

fn describe_machine() {
    println!(
        "platform {} {}, {} logical CPUs, release build",
        std::env::consts::OS,
        std::env::consts::ARCH,
        std::thread::available_parallelism().map_or(0, usize::from)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
#[ignore = "a measurement, not a check"]
async fn many_small_files() {
    describe_machine();
    let wanted = number("HANGAR_MEASURE_FILES", 100_000);
    let dir = TempDir::new("measure-small");
    let root = dir.path();
    let source = root.join("source");
    let started = Instant::now();
    for n in 0..wanted {
        let len = 1024 + (n.wrapping_mul(2_654_435_761) % 7169); // 1 KiB to 8 KiB
        write_noise(
            &source.join(format!("d{:04}/f{n}.bin", n / 100)),
            len,
            n + 1,
        );
    }
    println!(
        "{wanted} files made in {:.1} s, {:.0} MiB",
        started.elapsed().as_secs_f64(),
        mib(size_of_tree(&source))
    );
    tokio::time::sleep(Duration::from_secs(6)).await;

    let server = Server::start(root, "127.0.0.1:0").await;
    server.connect(root).await;
    let agent = Agent::start(settings(&root.join("agent")));
    let job = server
        .job_of(
            Method::Incremental,
            vec![dir.protocol("source")],
            Vec::new(),
        )
        .await;
    report_memory("start");

    let (first, took) = run_of(&server, job, BackupKind::Full, 1).await;
    describe("full", &first, took);
    assert_eq!(first.state, RunState::Succeeded);
    assert_eq!(first.stats.files, wanted);
    report_memory("the full backup");
    report_server(root, "after the full backup");
    the_list(&server, first.id).await;

    let (second, took) = run_of(&server, job, BackupKind::Incremental, 2).await;
    describe("incremental, nothing changed", &second, took);
    assert_eq!(second.state, RunState::Succeeded);
    assert_eq!(second.stats.files, wanted);
    assert_eq!(second.stats.files_read, 0);
    report_memory("the unchanged incremental run");

    // One file in a hundred has other content and another time.
    for n in (0..wanted).step_by(100) {
        let path = source.join(format!("d{:04}/f{n}.bin", n / 100));
        write_noise(&path, 2048 + n % 4096, n + 1_000_000);
    }
    tokio::time::sleep(Duration::from_secs(6)).await;
    let (third, took) = run_of(&server, job, BackupKind::Incremental, 3).await;
    describe("incremental, 1 % changed", &third, took);
    assert_eq!(third.state, RunState::Succeeded);
    assert_eq!(third.stats.files_read, wanted.div_ceil(100));
    report_memory("the changed incremental run");
    report_server(root, "after three runs");
    the_list(&server, third.id).await;

    // Reads and sends nothing new; the server reads every chunk again to check it.
    let (fourth, took) = run_of(&server, job, BackupKind::Full, 4).await;
    describe("full again", &fourth, took);
    assert_eq!(fourth.state, RunState::Succeeded);
    assert_eq!(fourth.stats.files, wanted);

    let took = restore(&server, &dir, third.id, "source", "restored").await;
    println!(
        "  restore speed: {:.0} files/s",
        wanted as f64 / took.as_secs_f64()
    );
    report_memory("the restore");
    let started = Instant::now();
    let (files, folders) = assert_same_tree(&source, &below(&dir, "restored", "source"));
    println!(
        "compared {files} files in {folders} folders (names, contents, times) in {:.1} s: equal",
        started.elapsed().as_secs_f64()
    );
    assert_eq!(files, wanted);

    agent.stop().await.unwrap();
    server.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
#[ignore = "a measurement, not a check"]
async fn large_files_and_a_copy() {
    describe_machine();
    let total = number("HANGAR_MEASURE_MIB", 2048) << 20;
    let dir = TempDir::new("measure-large");
    let root = dir.path();
    let source = root.join("source");
    let parts = 8u64;
    let started = Instant::now();
    for n in 0..parts {
        write_noise(
            &source.join(format!("a/large{n}.bin")),
            total / parts,
            n + 77,
        );
    }
    println!(
        "{:.0} MiB in {parts} files made in {:.1} s",
        mib(size_of_tree(&source)),
        started.elapsed().as_secs_f64()
    );
    tokio::time::sleep(Duration::from_secs(6)).await;

    let server = Server::start(root, "127.0.0.1:0").await;
    server.connect(root).await;
    let agent = Agent::start(settings(&root.join("agent")));
    let job = server
        .job_of(
            Method::Incremental,
            vec![dir.protocol("source")],
            Vec::new(),
        )
        .await;
    report_memory("start");

    let (first, took) = run_of(&server, job, BackupKind::Full, 1).await;
    describe("full", &first, took);
    assert_eq!(first.state, RunState::Succeeded);
    report_memory("the full backup");
    let one = report_server(root, "after the full backup");
    println!(
        "  server size against the plain size: {:.3}",
        one as f64 / first.stats.bytes as f64
    );

    // The same bytes once more, in another folder.
    let started = Instant::now();
    for n in 0..parts {
        let to = source.join(format!("b/large{n}.bin"));
        fs::create_dir_all(to.parent().unwrap()).unwrap();
        fs::copy(source.join(format!("a/large{n}.bin")), to).unwrap();
    }
    println!("copy made in {:.1} s", started.elapsed().as_secs_f64());
    tokio::time::sleep(Duration::from_secs(6)).await;
    let (second, took) = run_of(&server, job, BackupKind::Full, 2).await;
    describe("full with the copy", &second, took);
    assert_eq!(second.state, RunState::Succeeded);
    assert_eq!(second.stats.bytes, first.stats.bytes * 2);
    report_memory("the copy");
    let two = report_server(root, "after the copy");
    println!(
        "  the copy of {:.0} MiB added {:.1} MiB on the server; uploaded {:.1} MiB",
        mib(first.stats.bytes),
        mib(two.saturating_sub(one)),
        mib(second.stats.bytes_uploaded)
    );

    restore(&server, &dir, second.id, "source", "restored").await;
    report_memory("the restore");
    let started = Instant::now();
    let (files, _) = assert_same_tree(&source, &below(&dir, "restored", "source"));
    println!(
        "compared {files} files (names, contents, times) in {:.1} s: equal",
        started.elapsed().as_secs_f64()
    );
    assert_eq!(files, parts * 2);

    agent.stop().await.unwrap();
    server.stop().await;
}
