//! Checking before deleting against lists in the store, what a running backup is expected to be,
//! and a device that says nothing.

#[path = "common/backups.rs"]
#[allow(dead_code)]
mod backups;
#[path = "common/place.rs"]
mod place;

use std::sync::Arc;
use std::time::Duration;

use backups::*;
use hangar_backup_protocol::agent::{Counted, CoverEntry, CoverFound};
use hangar_backup_protocol::measure::{CoverAnswer, UncoveredWhy};
use hangar_backup_protocol::{reason, Reason, RunState, RunStats, Warning, MAX_WARNINGS};
use hangar_backup_server::app::App;
use hangar_backup_server::config::Config;
use hangar_backup_server::jobs::JobsError;
use hangar_backup_server::measure::{Asked, MeasureError};
use hangar_backup_server::proxies::TrustedProxies;

/// The time of change of the files of [`backups::file`].
const CHANGED_NS: i64 = 1_700_000_000_123_456_789;

fn there(path: &str, size: u64) -> CoverEntry {
    CoverEntry {
        path: path.into(),
        found: CoverFound::File {
            size,
            modified_ns: CHANGED_NS,
        },
    }
}

fn warning(path: &str, code: &str) -> Warning {
    Warning {
        path: path.into(),
        message: "told".into(),
        reason: Some(Reason {
            code: code.into(),
            detail: None,
        }),
    }
}

/// A backup of `/home/me/00000.txt` and `00001.txt` with these warnings.
async fn backed_up(folders: &Folders, warnings: Vec<Warning>) -> (Arc<App>, i64) {
    let app = app(folders).await;
    let job = add_job(&app.store, 1).await;
    let run = start(&app.store, job).await;
    let mut entries = home();
    for name in ["00000", "00001"] {
        put(&app.store, run, b"four").await.unwrap();
        entries.push(file(&format!("/home/me/{name}.txt"), &[b"four"]));
    }
    app.store.put_page(run, 0, entries).await.unwrap();
    let mut done = end(RunState::Warnings, 1);
    done.warnings = warnings;
    app.store.finish_run(run, done).await.unwrap();
    (app, job.device)
}

async fn check(app: &App, device: i64, folder: &str, found: Vec<CoverEntry>) -> CoverAnswer {
    let mut cover = app.store.cover(device, folder.into()).await.unwrap();
    cover.take(found).await;
    cover.answer(0, false)
}

fn both() -> Vec<CoverEntry> {
    vec![
        there("/home/me/00000.txt", 4),
        there("/home/me/00001.txt", 4),
    ]
}

#[tokio::test]
async fn a_file_that_changed_while_it_was_read_is_not_backed_up_for_sure() {
    let folders = Folders::new("cover-changed");
    let warnings = vec![warning("/home/me/00001.txt", reason::FILE_CHANGED)];
    let (app, device) = backed_up(&folders, warnings).await;
    let answer = check(&app, device, "/home/me", both()).await;
    assert_eq!(
        (answer.files, answer.covered, answer.partial),
        (2, 1, false)
    );
    assert_eq!(answer.uncovered[0].path, "/home/me/00001.txt");
    assert_eq!(answer.uncovered[0].why, UncoveredWhy::Changed);
    close(app).await;
}

/// With more warnings than are kept, nobody knows which files changed: only what a later run may
/// take over unread counts, which a changed file never is.
#[tokio::test]
async fn too_many_warnings_leave_only_what_was_surely_read_whole() {
    let folders = Folders::new("cover-truncated");
    let warnings = (0..MAX_WARNINGS)
        .map(|n| warning(&format!("/x/{n}"), reason::FILE_UNREADABLE))
        .collect();
    let (app, device) = backed_up(&folders, warnings).await;
    // `backups::file` has a time of change, so these two were read while nobody wrote.
    let answer = check(&app, device, "/home/me", both()).await;
    assert_eq!(answer.covered, 2);
    close(app).await;
}

#[tokio::test]
async fn what_the_device_says_out_of_place_makes_the_answer_a_partial_one() {
    let folders = Folders::new("cover-order");
    let (app, device) = backed_up(&folders, Vec::new()).await;
    let mut found = both();
    found.reverse();
    let answer = check(&app, device, "/home/me", found).await;
    assert_eq!((answer.files, answer.covered, answer.partial), (1, 1, true));

    let outside = vec![there("/home/other", 1), there("/home/me/../x", 1)];
    let answer = check(&app, device, "/home/me", outside).await;
    assert_eq!((answer.files, answer.partial), (0, true));

    let unreadable = vec![CoverEntry {
        path: "/home/me/closed".into(),
        found: CoverFound::Unreadable,
    }];
    let mut cover = app.store.cover(device, "/home/me".into()).await.unwrap();
    cover.take(unreadable).await;
    let answer = cover.answer(1, false);
    assert_eq!((answer.files, answer.unreadable), (0, 1));
    assert_eq!(answer.uncovered[0].why, UncoveredWhy::Unreadable);
    close(app).await;
}

#[tokio::test]
async fn a_running_backup_is_expected_to_be_like_the_one_before() {
    let folders = Folders::new("expected");
    let app = app(&folders).await;
    let job = add_job(&app.store, 1).await;
    let stats = |files, bytes| RunStats {
        files,
        bytes,
        ..RunStats::default()
    };
    let newest = || async {
        let mut run = app.jobs.runs(Default::default()).await.unwrap().remove(0);
        app.live(&mut run);
        run
    };

    let first = start(&app.store, job).await;
    assert_eq!(newest().await.expected, None, "nobody knows yet");
    let counted = Counted {
        files: 7,
        bytes: u64::MAX,
    };
    app.heard(first, Some("/home/me".into()), Some(counted));
    let run = newest().await;
    let expected = run.expected.unwrap();
    assert_eq!((expected.files, expected.bytes), (7, 1 << 53));
    assert!(expected.heard_ms > 0);
    assert_eq!(run.current_path.as_deref(), Some("/home/me"));

    app.store.put_page(first, 0, home()).await.unwrap();
    let mut done = end(RunState::Succeeded, 1);
    done.stats = stats(10, 1000);
    app.store.finish_run(first, done).await.unwrap();
    app.forget_run(first);
    assert_eq!(newest().await.expected, None, "it is over");

    let second = start(&app.store, job).await;
    app.heard(second, None, None);
    let run = newest().await;
    let expected = run.expected.unwrap();
    assert_eq!((expected.files, expected.bytes), (10, 1000));
    assert!(expected.heard_ms >= run.started_at * 1000);
    close(app).await;
}

#[tokio::test]
async fn a_device_that_says_nothing_is_silent_and_one_that_cannot_is_not_asked() {
    let folders = Folders::new("cover-silent");
    let config = Config {
        address: "127.0.0.1:0".parse().unwrap(),
        data: folders.data(),
        config: folders.config(),
        tls: false,
        public_url: None,
        agents: None,
        trusted_proxies: TrustedProxies::default(),
    };
    let store = folders.open().await.unwrap();
    let mut app = App::new(store, &config, None).await.unwrap();
    app.measure_wait = Duration::from_millis(100);
    let app = Arc::new(app);
    let device = add_job(&app.store, 1).await.device;

    let refused = app.cover(device, "/home".into()).await;
    assert!(
        matches!(refused, Err(MeasureError::Jobs(JobsError::Unsupported))),
        "{refused:?}"
    );
    sqlx::query("UPDATE devices SET features = 'measure' WHERE id = ?")
        .bind(device)
        .execute(&app.store.pool())
        .await
        .unwrap();
    let silent = app.cover(device, "/home".into()).await;
    assert!(matches!(silent, Ok(Asked::Silent)), "{silent:?}");
    for path in ["home", "C:/Users", "/a/../b"] {
        let refused = app.cover(device, path.into()).await;
        assert!(
            matches!(refused, Err(MeasureError::Jobs(JobsError::Paths))),
            "{path}"
        );
    }
    close(app).await;
}
