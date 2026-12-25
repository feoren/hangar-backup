//! A folder nested far deeper than anybody means to, which any user may make: it must not keep the
//! rest of the computer from being backed up or restored.

mod support;

use std::fs;
use std::time::Instant;

use hangar_backup_protocol::admin::RestoreRequest;
use hangar_backup_protocol::agent::{CommandResult, Existing, RestoreTarget};
use hangar_backup_protocol::RunState;
use support::real::{now_ms, Server};
use support::{make_deep, remove_deep, settings, Agent, TempDir};

/// Far beyond what any program makes, and on Linux beyond the longest path the system takes. Deeper
/// ones work as well, but take minutes.
const LEVELS: usize = if cfg!(windows) { 600 } else { 1500 };

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_rest_is_backed_up_and_restored_beside_a_very_deep_folder() {
    let dir = TempDir::new("deep");
    #[cfg(windows)]
    support::close_to_others(dir.path());
    let source = dir.path().join("source");
    let deep = source.join("deep");
    make_deep(&deep, LEVELS);
    fs::write(source.join("z"), "beside it").unwrap();

    let server = Server::start(dir.path(), "127.0.0.1:0").await;
    server.connect(dir.path()).await;
    let agent = Agent::start(settings(&dir.path().join("agent")));
    let job = server.job(vec![dir.protocol("source")], Vec::new()).await;
    let begun = Instant::now();
    server.order(job).await;
    // Much longer than the waits of the other tests: every level is opened from the top.
    let run = loop {
        let runs = server.app.jobs.runs(Default::default()).await.unwrap();
        if let Some(run) = runs.into_iter().find(|run| run.finished_at.is_some()) {
            break run;
        }
        assert!(begun.elapsed().as_secs() < 500, "the run does not end");
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    };
    eprintln!(
        "backup of {LEVELS} levels: {:?}, {:?}, {:?}",
        begun.elapsed(),
        run.state,
        run.stats
    );
    assert!(
        run.state.has_snapshot(),
        "{:?} {:?}",
        run.state,
        run.message
    );
    let snapshot = run.id;
    let held = server.read_back(snapshot).await;
    let beside = dir.protocol("source/z");
    assert_eq!(held[&beside].content.as_deref(), Some(&b"beside it"[..]));
    let bottom = format!("{}{}/f", dir.protocol("source/deep"), "/d".repeat(LEVELS));
    // macOS takes no path of more than 1023 bytes: what lies deeper is left out, and the run says so.
    let has_bottom = held.contains_key(&bottom);
    let is_told = cfg!(target_os = "macos") && run.state == RunState::Warnings;
    assert!(has_bottom || is_told, "the deepest file is missing");

    let begun = Instant::now();
    let request = RestoreRequest {
        device_id: None,
        paths: Vec::new(),
        target: RestoreTarget::Folder {
            path: dir.protocol("new"),
        },
        existing: Existing::Keep,
        copy_label: None,
        offset_minutes: 0,
    };
    let ordered = server
        .app
        .commands
        .order_restore(snapshot, request, now_ms());
    let command = ordered.await.unwrap().id;
    server.app.changes.send_replace(());
    let result = loop {
        if let Some(result) = server.app.commands.status(command).await.unwrap().result {
            break result;
        }
        assert!(begun.elapsed().as_secs() < 500, "the restore does not end");
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    };
    let CommandResult::Restored {
        files,
        failed,
        warnings,
        ..
    } = result
    else {
        panic!("{result:?}");
    };
    eprintln!(
        "restore: {:?}, {files} files, {failed} failed, {:?}",
        begun.elapsed(),
        warnings.first().map(|warning| &warning.message)
    );
    let below = format!(
        "new/{}",
        dir.protocol("source")
            .replacen(':', "", 1)
            .trim_start_matches('/')
    );
    let restored = dir.path().join(&below);
    assert_eq!(fs::read_to_string(restored.join("z")).unwrap(), "beside it");
    // Either all of it came, or what did not is named.
    let too_deep =
        |warning: &hangar_backup_protocol::Warning| warning.message.contains("too deeply");
    assert!(
        (files, failed) == (1 + u64::from(has_bottom), 0) || warnings.iter().any(too_deep),
        "{files} {failed} {warnings:?}"
    );

    agent.stop().await.unwrap();
    server.stop().await;
    remove_deep(&deep);
    remove_deep(&restored.join("deep"));
}
