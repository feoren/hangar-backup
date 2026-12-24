//! What the server does by itself: deleting old backups and giving their space back.

use std::sync::Arc;

use hangar_backup_protocol::admin::SweepBlocked;
use hangar_backup_protocol::agent::FinishRun;
use hangar_backup_protocol::{reason, Reason, RunState, RunStats, Warning};
use hangar_backup_server::app::App;
use hangar_backup_server::store::{NewRun, Store, StoreError};

mod common;
use common::backups::*;

/// A backup of `files` files with the same content, which also says that it has that many.
async fn back_up_files(app: &App, job: NewRun, content: &[u8], files: u64) -> i64 {
    back_up_claiming(app, job, content, files, files).await
}

/// A backup of `files` files that says it has `claimed`.
async fn back_up_claiming(app: &App, job: NewRun, content: &[u8], files: u64, claimed: u64) -> i64 {
    let run = start(&app.store, job).await;
    put(&app.store, run, content).await.unwrap();
    let mut entries = home();
    for index in 0..files {
        entries.push(file(&format!("/home/me/{index:05}"), &[content]));
    }
    app.store.put_page(run, 0, entries).await.unwrap();
    let finish = FinishRun {
        stats: RunStats {
            files: claimed,
            ..RunStats::default()
        },
        ..end(RunState::Succeeded, 1)
    };
    app.store.finish_run(run, finish).await.unwrap();
    run.run
}

#[tokio::test]
async fn old_backups_go_with_their_chunks_and_an_empty_one_pushes_none_out() {
    let folders = Folders::new("retention");
    let app = app(&folders).await;
    let job = add_job(&app.store, 1).await;
    let mut ids = Vec::new();
    for content in [b"1", b"2", b"3"] {
        ids.push(back_up_files(&app, job, content, 5).await);
    }
    app.clean().await;
    assert_eq!(left(&app).await, ids, "no rule, nothing goes");

    keep_last(&app, job.job, 2).await;
    // While a backup runs nothing of its job is deleted.
    let run = start(&app.store, job).await;
    app.clean().await;
    assert_eq!(left(&app).await, ids);
    let failed = end(RunState::Failed, 0);
    app.store.finish_run(run, failed).await.unwrap();

    age(&app, job.job, 30).await;
    app.clean().await;
    assert_eq!(left(&app).await, ids[1..]);
    while folders.files("chunks").len() > 2 {
        app.clean().await;
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    for id in &ids[1..] {
        assert_eq!(read_back(&app.store, *id).await.len(), 5);
    }
    assert_eq!(app.sweep_blocked(), None);

    let empty = back_up_files(&app, job, b"4", 0).await;
    app.clean().await;
    assert_eq!(left(&app).await, [ids[1], ids[2], empty]);
}

#[tokio::test]
async fn a_damaged_backup_is_named_until_it_is_deleted() {
    let folders = Folders::new("retention-blocked");
    let app = app(&folders).await;
    let job = add_job(&app.store, 1).await;
    let damaged = back_up(&app.store, job, &[b"one"]).await;
    std::fs::remove_file(&folders.files("pages")[0]).unwrap();
    let good = back_up(&app.store, job, &[b"two"]).await;
    app.clean().await;
    let blocked = SweepBlocked {
        snapshot_id: Some(damaged),
    };
    assert_eq!(app.sweep_blocked(), Some(blocked));
    assert_eq!(folders.files("chunks").len(), 2);
    app.store.delete_snapshot(damaged).await.unwrap();
    app.clean().await;
    assert_eq!(app.sweep_blocked(), None);
    assert_eq!(folders.files("chunks").len(), 1);
    assert_eq!(read_back(&app.store, good).await, [b"two"]);
    assert!(matches!(
        app.store.delete_snapshot(damaged).await,
        Err(StoreError::NoSnapshot(_))
    ));
}

/// The copy knows an older rule than the admin has set since.
#[tokio::test]
async fn an_older_copy_of_the_database_deletes_nothing_by_its_old_rules() {
    let folders = Folders::new("retention-older");
    let older = app(&folders).await;
    let job = add_job(&older.store, 1).await;
    keep_last(&older, job.job, 1).await;
    let mut ids = vec![back_up_files(&older, job, b"1", 5).await];
    Arc::into_inner(older).unwrap().store.close().await;
    let copy = std::fs::read(folders.data().join(DATABASE)).unwrap();

    let newer = app(&folders).await;
    keep_last(&newer, job.job, 100).await;
    for content in [b"2", b"3", b"4"] {
        ids.push(back_up_files(&newer, job, content, 5).await);
    }
    Arc::into_inner(newer).unwrap().store.close().await;
    std::fs::write(folders.data().join(DATABASE), copy).unwrap();

    let app = app(&folders).await;
    app.clean().await;
    assert_eq!(left(&app).await, ids);
    assert!(app.store.retention_held().await.unwrap());
    // Those taken in from their manifests are counted before anything goes.
    let uncounted = "SELECT COUNT(*) FROM run_pages WHERE files IS NULL";
    let uncounted = sqlx::query_scalar::<_, i64>(uncounted);
    assert_eq!(uncounted.fetch_one(&app.store.pool()).await.unwrap(), 3);
    age(&app, job.job, 30).await;
    app.store.resume_retention().await.unwrap();
    app.clean().await;
    assert_eq!(left(&app).await, ids[3..]);
}

/// One device says that it has more files than there are numbers.
#[tokio::test]
async fn no_device_stops_the_retention_of_the_others() {
    let folders = Folders::new("retention-hostile");
    let app = app(&folders).await;
    let hostile = add_job(&app.store, 1).await;
    let job = add_job(&app.store, 2).await;
    for one in [hostile, job] {
        keep_last(&app, one.job, 1).await;
    }
    let bad = back_up_claiming(&app, hostile, b"x", 1, u64::MAX).await;
    back_up_files(&app, job, b"1", 5).await;
    let newest = back_up_files(&app, job, b"2", 5).await;
    age(&app, job.job, 30).await;
    app.clean().await;
    assert_eq!(left(&app).await, [bad, newest]);
    // Also one that is in the database since before there was a limit.
    let stats = r#"UPDATE runs SET stats = '{"files":18446744073709551615}' WHERE id = ?"#;
    let changed = sqlx::query(stats).bind(bad);
    changed.execute(&app.store.pool()).await.unwrap();
    let last = back_up_files(&app, job, b"3", 5).await;
    age(&app, job.job, 30).await;
    app.clean().await;
    assert_eq!(left(&app).await, [bad, last]);
}

/// A device that was taken over says it backed up a billion files, again and again, and sends
/// none. Retention goes by what the server counted.
#[tokio::test]
async fn empty_runs_that_claim_many_files_push_out_no_real_backup() {
    let folders = Folders::new("retention-claims");
    let app = app(&folders).await;
    let job = add_job(&app.store, 1).await;
    keep_last(&app, job.job, 3).await;
    let mut real = Vec::new();
    for content in [b"1", b"2", b"3"] {
        real.push(back_up_files(&app, job, content, 5).await);
    }
    // Beyond the two weeks that `keep_last` keeps in any case.
    age(&app, job.job, 30).await;
    let claimed = 1_000_000_000;
    for round in 0..20 {
        let run = start(&app.store, job).await;
        // Half of them without a page, the others with folders alone.
        let pages = if round % 2 == 0 {
            0
        } else {
            app.store.put_page(run, 0, home()).await.unwrap();
            1
        };
        let finish = FinishRun {
            stats: RunStats {
                files: claimed,
                ..RunStats::default()
            },
            ..end(RunState::Succeeded, pages)
        };
        app.store.finish_run(run, finish).await.unwrap();
        app.clean().await;
    }
    assert_eq!(
        left(&app).await.len(),
        23,
        "nothing goes while the empty ones are young"
    );
    age(&app, job.job, 30).await;
    app.clean().await;
    let kept = left(&app).await;
    for id in &real {
        assert!(kept.contains(id), "real backup {id} was deleted");
        assert_eq!(read_back(&app.store, *id).await.len(), 5);
    }
    // The three newest empty ones, by the rule; the good ones beside them.
    assert_eq!(kept.len(), 6);
}

/// A device that was taken over makes small real backups one after the other.
#[tokio::test]
async fn many_quick_backups_push_out_nothing_younger_than_two_weeks() {
    let folders = Folders::new("retention-floor");
    let app = app(&folders).await;
    let job = add_job(&app.store, 1).await;
    keep_last(&app, job.job, 1).await;
    let good = back_up_files(&app, job, b"good", 5).await;
    age(&app, job.job, 13).await;
    let mut all = vec![good];
    for round in 0..10_u8 {
        all.push(back_up_files(&app, job, &[round], 1).await);
        app.clean().await;
    }
    assert_eq!(left(&app).await, all);
    age(&app, job.job, 15).await;
    app.clean().await;
    // All beyond two weeks now: the rule keeps the newest, which is a full one.
    assert_eq!(left(&app).await, [all[10]]);
}

/// A backup that starts stops the sweep; the rest must not wait for a day.
#[tokio::test]
async fn an_interrupted_sweep_goes_on_soon() {
    let folders = Folders::new("retention-interrupted");
    let app = app(&folders).await;
    let job = add_job(&app.store, 1).await;
    let old = back_up(&app.store, job, &[b"one"]).await;
    app.clean().await;
    app.store.delete_snapshot(old).await.unwrap();
    let run = start(&app.store, job).await;
    app.clean().await;
    assert_eq!(folders.files("chunks").len(), 1);
    assert_eq!(app.store.unswept().await.unwrap(), [old]);
    let failed = end(RunState::Failed, 0);
    app.store.finish_run(run, failed).await.unwrap();
    while !folders.files("chunks").is_empty() {
        app.clean().await;
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert!(app.store.unswept().await.unwrap().is_empty());
}

/// More damaged pages without a count than are read in one round, and their names come first: the
/// pages of the other jobs must still be counted.
#[tokio::test]
async fn damaged_pages_without_a_count_hold_up_no_other_job() {
    let folders = Folders::new("retention-damaged-uncounted");
    let app = app(&folders).await;
    let damaged = add_job(&app.store, 1).await;
    let job = add_job(&app.store, 2).await;
    keep_last(&app, job.job, 1).await;
    let broken = back_up_files(&app, damaged, b"x", 1).await;
    for page in 1..=65_u8 {
        // Pages that are not on the disk, named before any real one.
        let mut object = [0_u8; 32];
        object[31] = page;
        sqlx::query("INSERT INTO run_pages (run_id, page, object) VALUES (?, ?, ?)")
            .bind(broken)
            .bind(i64::from(page))
            .bind(object.as_slice())
            .execute(&app.store.pool())
            .await
            .unwrap();
    }
    let old = back_up_files(&app, job, b"1", 5).await;
    let newest = back_up_files(&app, job, b"2", 5).await;
    // As if taken in from their manifests.
    sqlx::query("UPDATE run_pages SET files = NULL WHERE run_id IN (?, ?)")
        .bind(old)
        .bind(newest)
        .execute(&app.store.pool())
        .await
        .unwrap();
    age(&app, job.job, 30).await;
    for _ in 0..3 {
        app.clean().await;
    }
    assert_eq!(left(&app).await, [broken, newest]);
}

/// The copy was made while the last backup ran, so the run itself is in it.
#[tokio::test]
async fn a_copy_made_during_a_backup_deletes_nothing_by_its_old_rules() {
    let folders = Folders::new("retention-copy-running");
    let older = app(&folders).await;
    let job = add_job(&older.store, 1).await;
    keep_last(&older, job.job, 1).await;
    let first = back_up_files(&older, job, b"1", 5).await;
    let run = start(&older.store, job).await;
    Arc::into_inner(older).unwrap().store.close().await;
    let copy = std::fs::read(folders.data().join(DATABASE)).unwrap();
    let newer = app(&folders).await;
    let database = newer.store.pool();
    let running = sqlx::query("UPDATE runs SET state = 'running', finished_ms = NULL WHERE id = ?");
    running.bind(run.run).execute(&database).await.unwrap();
    drop(database);
    // As good as the first one, so the old rule would let that go.
    let mut finish = end(RunState::Succeeded, 0);
    finish.stats.files = 5;
    newer.store.finish_run(run, finish).await.unwrap();
    Arc::into_inner(newer).unwrap().store.close().await;
    std::fs::write(folders.data().join(DATABASE), copy).unwrap();

    let app = app(&folders).await;
    app.clean().await;
    assert!(app.store.retention_held().await.unwrap());
    assert_eq!(left(&app).await, [first, run.run]);
}

/// A warning of any kind keeps a small backup from pushing out larger ones, also one that says every
/// file is there: deleting is the one thing nobody can take back.
#[tokio::test]
async fn small_backups_with_a_warning_push_no_large_ones_out() {
    for (reason, large_stay) in [
        (Some(reason::FILE_IN_USE), true),
        (Some(reason::FILE_CHANGED), true),
        (Some(reason::HOOK_AFTER_FAILED), true),
        (None, false),
    ] {
        let name = reason.unwrap_or("none");
        let folders = Folders::new(&format!("retention-small-{name}"));
        let app = app(&folders).await;
        let job = add_job(&app.store, 1).await;
        let mut ids = Vec::new();
        for content in [b"1", b"2"] {
            ids.push(back_up_files(&app, job, content, 9).await);
        }
        for content in [b"3", b"4", b"5"] {
            let run = start(&app.store, job).await;
            put(&app.store, run, content).await.unwrap();
            let mut entries = home();
            entries.push(file("/home/me/left", &[content]));
            app.store.put_page(run, 0, entries).await.unwrap();
            let mut end = end(RunState::Succeeded, 1);
            end.stats.files = 1;
            end.warnings = Vec::from_iter(reason.map(|code| Warning {
                path: "/home/me/x".into(),
                message: "x".into(),
                reason: Some(Reason {
                    code: code.into(),
                    detail: None,
                }),
            }));
            app.store.finish_run(run, end).await.unwrap();
            ids.push(run.run);
        }
        age(&app, job.job, 30).await;
        keep_last(&app, job.job, 3).await;
        app.clean().await;
        let kept = if large_stay { &ids[..] } else { &ids[2..] };
        assert_eq!(left(&app).await, kept, "{name}");
        close(app).await;
    }
}

async fn back_up_with(app: &App, job: NewRun, files: u64, warning: Option<&str>) -> i64 {
    let run = start(&app.store, job).await;
    let content = run.run.to_string().into_bytes();
    put(&app.store, run, &content).await.unwrap();
    let mut entries = home();
    for index in 0..files {
        entries.push(file(&format!("/home/me/{index:05}"), &[&content]));
    }
    app.store.put_page(run, 0, entries).await.unwrap();
    let mut end = end(RunState::Succeeded, 1);
    end.stats.files = files;
    end.warnings = Vec::from_iter(warning.map(|code| Warning {
        path: "/media/photos".into(),
        message: "x".into(),
        reason: Some(Reason {
            code: code.into(),
            detail: None,
        }),
    }));
    app.store.finish_run(run, end).await.unwrap();
    run.run
}

/// The job backs up the computer and a drive that is away for longer. What is left of it may well be
/// more than half of the files, and still none of it is the last backup of the drive.
#[tokio::test]
async fn backups_without_a_whole_path_push_none_out_that_have_it() {
    for (files, on_connect, code) in [
        (12, true, "drive_missing"),
        (9, true, "drive_missing"),
        (12, false, "path_missing"),
        (9, false, "path_missing"),
        (12, false, "path_empty"),
        (12, true, "drive_moved"),
        (12, false, "drive_removed"),
    ] {
        let name = format!("{code}-{files}");
        let folders = Folders::new(&format!("retention-path-{name}"));
        let app = app(&folders).await;
        let job = add_job(&app.store, 1).await;
        if on_connect {
            sqlx::query(
                "UPDATE jobs SET settings = json_set(settings, '$.on_connect',
                   json('{\"volume\":\"7a1b\",\"every_hours\":24}'))",
            )
            .execute(&app.store.pool())
            .await
            .unwrap();
        }
        keep_last(&app, job.job, 2).await;
        let mut ids = Vec::new();
        for _ in 0..3 {
            ids.push(back_up_with(&app, job, 20, None).await);
        }
        for _ in 0..4 {
            ids.push(back_up_with(&app, job, files, Some(code)).await);
        }
        age(&app, job.job, 30).await;
        app.clean().await;
        // Of both kinds as many as the rule says, and not all.
        assert_eq!(left(&app).await, [ids[1], ids[2], ids[5], ids[6]], "{name}");
        close(app).await;

        // A database made anew knows it as well.
        std::fs::remove_file(folders.data().join(DATABASE)).unwrap();
        let rebuilt = Store::rebuild(&folders.data(), &folders.config()).await;
        assert_eq!(rebuilt.unwrap().snapshots, 4);
        let app = common::backups::app(&folders).await;
        app.store.resume_retention().await.unwrap();
        for _ in 0..2 {
            ids.push(back_up_with(&app, job, files, Some(code)).await);
        }
        // Each one that is new is compared before the rule goes on.
        age(&app, job.job, 30).await;
        app.clean().await;
        assert_eq!(left(&app).await, [ids[1], ids[2], ids[7], ids[8]], "{name}");

        // The admin takes the path out of the job, so nothing is missing any more.
        for _ in 0..2 {
            ids.push(back_up_with(&app, job, files, None).await);
        }
        age(&app, job.job, 30).await;
        app.clean().await;
        assert_eq!(left(&app).await, ids[9..], "{name}");
        close(app).await;
    }
}

/// A path of the job can be missing for any reason. Only where the warning is about the path itself:
/// one about something in it says nothing about the rest.
#[tokio::test]
async fn a_warning_about_a_path_of_the_job_means_that_it_is_missing() {
    let linux = ("linux", ["/home/me", "/srv/"], "/home/me");
    let windows = ("windows", ["c:/Users", "D:"], "C:/Users");
    for (case, (platform, paths, root), code, about, lacks) in [
        (0, linux, reason::FOLDER_CHANGED, "/srv", true),
        (1, linux, reason::FILE_UNREADABLE, "/home/me", true),
        (2, linux, reason::PATH_IS_LINK, "/srv", true),
        (3, linux, reason::FILE_IN_USE, "/home/me", true),
        (4, linux, reason::FOLDER_CHANGED, "/home/me/a", false),
        (5, linux, reason::FILE_UNREADABLE, "/srv/a", false),
        (6, linux, reason::FILE_UNREADABLE, "/home", false),
        (7, linux, reason::FILE_UNREADABLE, "/SRV", false),
        (8, linux, reason::FILE_CHANGED, "/home/me", false),
        (9, linux, reason::HOOK_AFTER_FAILED, "/home/me", false),
        (10, windows, reason::FOLDER_CHANGED, "D:", true),
        (11, windows, reason::FILE_UNREADABLE, "C:/USERS", true),
        (12, windows, reason::FILE_UNREADABLE, "C:/USERS/me", false),
    ] {
        let folders = Folders::new(&format!("retention-about-{case}"));
        let app = app(&folders).await;
        let job = add_job(&app.store, 1).await;
        sqlx::query("UPDATE devices SET platform = ?")
            .bind(platform)
            .execute(&app.store.pool())
            .await
            .unwrap();
        sqlx::query("UPDATE jobs SET settings = json_set(settings, '$.paths', json(?))")
            .bind(serde_json::json!(paths).to_string())
            .execute(&app.store.pool())
            .await
            .unwrap();
        let run = start(&app.store, job).await;
        app.store
            .put_page(run, 0, vec![folder(root)])
            .await
            .unwrap();
        let mut end = end(RunState::Succeeded, 1);
        end.warnings = vec![Warning {
            path: about.into(),
            message: "x".into(),
            reason: Some(Reason {
                code: code.into(),
                detail: None,
            }),
        }];
        app.store.finish_run(run, end).await.unwrap();
        let told = async |app: &App| -> bool {
            sqlx::query_scalar("SELECT lacks_path FROM runs")
                .fetch_one(&app.store.pool())
                .await
                .unwrap()
        };
        assert_eq!(told(&app).await, lacks, "{code} {about}");
        close(app).await;
        std::fs::remove_file(folders.data().join(DATABASE)).unwrap();
        Store::rebuild(&folders.data(), &folders.config())
            .await
            .unwrap();
        let app = common::backups::app(&folders).await;
        assert_eq!(told(&app).await, lacks, "{code} {about}, made anew");
        close(app).await;
    }
}
