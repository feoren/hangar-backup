//! Trials of a restore: what is picked, when it is ordered, and what counts as a failure.

use hangar_backup_protocol::agent::{Action, CommandResult};
use hangar_backup_protocol::ease::TrialSettings;
use hangar_backup_protocol::{Entry, RunState};
use hangar_backup_server::app::App;
use hangar_backup_server::notices::Disk;
use hangar_backup_server::store::{NewRun, StoreError};
use serde_json::{json, Value};

mod common;
use common::backups::*;
use common::fakes::*;
use common::{enrollment, Server};

const HOUR: i64 = 60 * 60 * 1000;
const DAY: i64 = 24 * HOUR;

fn now_ms() -> i64 {
    let since = std::time::UNIX_EPOCH.elapsed().unwrap();
    i64::try_from(since.as_millis()).unwrap()
}

/// A job whose device says that it can, and that it is there at `now`.
async fn able(app: &App, token: u8, now: i64) -> NewRun {
    let job = add_job(&app.store, token).await;
    sqlx::query("UPDATE devices SET features = 'trial' WHERE id = ?")
        .bind(job.device)
        .execute(&app.store.pool())
        .await
        .unwrap();
    there(app, now).await;
    job
}

async fn there(app: &App, now: i64) {
    sqlx::query("UPDATE devices SET last_seen_ms = ?")
        .bind(now)
        .execute(&app.store.pool())
        .await
        .unwrap();
}

/// What the device of the job is asked to try, with the id of the command.
async fn asked(app: &App, job: NewRun) -> Option<(i64, i64, Vec<String>)> {
    let mut connection = app.store.pool().acquire().await.unwrap();
    let found = app.commands.for_device(&mut connection, job.device, &[]);
    let found = found.await.unwrap();
    drop(connection);
    let mut commands = app.commands.hand_over(found).await.unwrap();
    assert!(commands.len() <= 1);
    commands.pop().map(|command| match command.action {
        Action::TryRestore {
            snapshot_id, paths, ..
        } => (command.id, snapshot_id, paths),
        other => panic!("{other:?}"),
    })
}

fn restored(files: u64, failed: u64) -> CommandResult {
    CommandResult::Restored {
        files,
        bytes: files.saturating_mul(5),
        kept: 0,
        failed,
        warnings: Vec::new(),
    }
}

async fn answer(app: &App, job: NewRun, result: CommandResult, now: i64) {
    let (id, ..) = asked(app, job).await.expect("a trial");
    let answered = app.commands.answer(job.device, id, result, now);
    answered.await.unwrap();
}

async fn next(app: &App, now: i64) -> bool {
    there(app, now).await;
    app.commands.try_next(&app.store, now).await.unwrap()
}

/// A backup of these pages, whose files hold nothing or `0123456789`.
async fn list(app: &App, job: NewRun, pages: Vec<Vec<Entry>>) -> i64 {
    let run = start(&app.store, job).await;
    put(&app.store, run, b"0123456789").await.unwrap();
    let count = u32::try_from(pages.len()).unwrap();
    for (number, page) in (0..).zip(pages) {
        app.store.put_page(run, number, page).await.unwrap();
    }
    let end = end(RunState::Succeeded, count);
    app.store.finish_run(run, end).await.unwrap();
    run.run
}

#[tokio::test]
async fn a_few_files_are_picked_from_everywhere() {
    let folders = Folders::new("trial-sample");
    let app = app(&folders).await;
    let job = add_job(&app.store, 1).await;
    let mut pages = vec![home()];
    for page in 0..10 {
        let names = (0..20).map(|index| format!("/home/me/{page}-{index:02}"));
        pages.push(names.map(|path| file(&path, &[b"0123456789"])).collect());
    }
    let snapshot = list(&app, job, pages).await;
    let mut seen = std::collections::HashSet::new();
    for _ in 0..20 {
        let picked = app.store.sample(snapshot, 5, 1000).await.unwrap();
        assert_eq!(picked.len(), 5);
        let pages: std::collections::HashSet<_> = picked.iter().map(|path| &path[..11]).collect();
        assert_eq!(pages.len(), 5, "from five pages: {picked:?}");
        seen.extend(picked);
    }
    assert!(seen.len() > 20, "not the same ones each time");
    assert_eq!(app.store.sample(snapshot, 5, 25).await.unwrap().len(), 2);
    // Each is larger than allowed: then the smallest.
    assert_eq!(app.store.sample(snapshot, 5, 9).await.unwrap().len(), 1);
    close(app).await;
}

#[tokio::test]
async fn an_empty_file_is_only_the_last_resort() {
    let folders = Folders::new("trial-empty-files");
    let app = app(&folders).await;
    let job = add_job(&app.store, 1).await;
    let snapshot = back_up(&app.store, job, &[b"large content", b"small"]).await;
    let picked = app.store.sample(snapshot, 5, 4).await.unwrap();
    assert_eq!(picked, ["/home/me/00001.txt"]);
    let empty = [home(), vec![file("/home/me/empty", &[])]].concat();
    let snapshot = list(&app, job, vec![empty]).await;
    let picked = app.store.sample(snapshot, 5, 1000).await.unwrap();
    assert_eq!(picked, ["/home/me/empty"]);
    let snapshot = list(&app, job, vec![home()]).await;
    assert!(app
        .store
        .sample(snapshot, 5, 1000)
        .await
        .unwrap()
        .is_empty());
    close(app).await;
}

#[tokio::test]
async fn trials_are_ordered_one_after_the_other_and_again_after_a_week() {
    let folders = Folders::new("trial-schedule");
    let app = app(&folders).await;
    let now = now_ms();
    let first = able(&app, 1, now).await;
    let second = able(&app, 2, now).await;
    let snapshot = back_up(&app.store, first, &[b"one"]).await;
    back_up(&app.store, second, &[b"two"]).await;

    app.commands
        .save_trials(TrialSettings { every_days: None })
        .await
        .unwrap();
    assert!(!next(&app, now).await, "only by hand");
    app.commands
        .save_trials(TrialSettings {
            every_days: Some(7),
        })
        .await
        .unwrap();
    app.commands
        .try_next(&app.store, now + 10 * HOUR)
        .await
        .unwrap();
    assert!(asked(&app, first).await.is_none(), "nobody is there");

    let run = start(&app.store, first).await;
    let other = start(&app.store, second).await;
    assert!(!next(&app, now).await, "both are backing up");
    app.store
        .finish_run(run, end(RunState::Failed, 0))
        .await
        .unwrap();
    assert!(next(&app, now).await);
    let (_, of, paths) = asked(&app, first).await.unwrap();
    assert_eq!(
        (of, paths),
        (snapshot, vec!["/home/me/00000.txt".to_owned()])
    );
    app.store
        .finish_run(other, end(RunState::Failed, 0))
        .await
        .unwrap();

    assert!(!next(&app, now + HOUR / 2).await, "not at the same time");
    answer(&app, first, restored(1, 0), now + HOUR).await;
    assert!(next(&app, now + 3 * HOUR).await);
    answer(&app, second, restored(1, 0), now + 3 * HOUR).await;
    for hours in 4..7 * 24 {
        assert!(!next(&app, now + hours * HOUR).await, "{hours}");
    }
    assert!(next(&app, now + 7 * DAY + 2 * HOUR).await);
    assert!(asked(&app, first).await.is_some());
    let status = app.commands.trials().await.unwrap();
    assert_eq!(status.jobs.len(), 2);
    assert_eq!((status.jobs[0].files, status.jobs[0].bytes), (1, 5));
    close(app).await;
}

#[tokio::test]
async fn a_silent_device_did_not_fail_and_is_not_asked_all_day() {
    let folders = Folders::new("trial-silent");
    let app = app(&folders).await;
    let now = now_ms();
    let job = able(&app, 1, now).await;
    back_up(&app.store, job, &[b"one"]).await;
    assert!(next(&app, now).await);
    app.commands.tidy(now + DAY + 1).await.unwrap();
    assert!(asked(&app, job).await.is_none(), "withdrawn");
    assert!(app.commands.trials().await.unwrap().jobs.is_empty());
    assert!(next(&app, now + DAY + 2).await);

    // The admin does not want it now.
    let (id, ..) = asked(&app, job).await.unwrap();
    app.commands.cancel(id, now + DAY + 3).await.unwrap();
    assert!(!next(&app, now + DAY + 2 * HOUR).await);
    assert!(app.commands.trials().await.unwrap().jobs.is_empty());
    assert!(next(&app, now + 2 * DAY + HOUR).await);
    close(app).await;
}

#[tokio::test]
async fn a_backup_without_files_is_no_failure_but_a_damaged_list_is() {
    let folders = Folders::new("trial-nothing");
    let app = app(&folders).await;
    let now = now_ms();
    let job = able(&app, 1, now).await;
    let run = start(&app.store, job).await;
    app.store.put_page(run, 0, home()).await.unwrap();
    app.store
        .finish_run(run, end(RunState::Succeeded, 1))
        .await
        .unwrap();
    assert!(!next(&app, now).await);
    let empty = app.commands.trials().await.unwrap().jobs;
    assert_eq!((empty[0].files, empty[0].failed), (0, 0));

    back_up(&app.store, job, &[b"one"]).await;
    for page in folders.files("pages") {
        std::fs::write(page, [1; 60]).unwrap();
    }
    assert!(!next(&app, now + 8 * DAY).await);
    let damaged = app.commands.trials().await.unwrap().jobs;
    assert_eq!(damaged[0].failed, 1);
    assert!(damaged[0].message.is_some());
    close(app).await;
}

#[tokio::test]
async fn what_the_device_does_not_name_is_not_restored() {
    let folders = Folders::new("trial-numbers");
    let app = app(&folders).await;
    let now = now_ms();
    let job = able(&app, 1, now).await;
    back_up(&app.store, job, &[b"one", b"two", b"three"]).await;
    let order = || app.commands.order_trial(&app.store, job.job, now);
    let failed = CommandResult::Failed {
        message: "no room in /secret".into(),
        reason: None,
        warnings: Vec::new(),
    };
    for (result, files, wrong) in [
        (restored(3, 0), 3, 0),
        (restored(1, 0), 1, 2),
        (restored(3, 1), 2, 1),
        (restored(u64::MAX, 0), 3, 0),
        (restored(0, u64::MAX), 0, 3),
        // It could not try, so nothing is wrong with the backup.
        (failed, 0, 0),
    ] {
        order().await.unwrap();
        // The bytes are the device's word; the browser has to read them.
        answer(&app, job, result, now).await;
        let told = app.commands.trials().await.unwrap().jobs;
        assert_eq!((told[0].files, told[0].failed), (files, wrong));
        assert!(told[0].bytes <= 1 << 53);
    }
    close(app).await;
}

#[tokio::test]
async fn a_failure_is_a_notice_without_paths() {
    let folders = Folders::new("trial-notice");
    let web = Web::start().await;
    let app = app(&folders).await;
    let settings = json!({
        "channels": [{ "type": "webhook", "url": web.url("/hook") }],
        "events": ["trial_failed"], "overdue_days": 5, "language": "en"
    });
    let settings = serde_json::from_value(settings).unwrap();
    app.notices.save(settings).await.unwrap();
    let now = now_ms();
    let job = able(&app, 1, now).await;
    back_up(&app.store, job, &[b"one"]).await;
    let round = async |result: Option<CommandResult>, now: i64| {
        if let Some(result) = result {
            app.commands
                .order_trial(&app.store, job.job, now)
                .await
                .unwrap();
            answer(&app, job, result, now).await;
        }
        let disk = Some(Disk {
            free: 1 << 40,
            total: 1 << 41,
        });
        app.notices.look(disk, now).await.unwrap();
        app.notices.deliver(&app.outgoing, now).await.unwrap();
        web.take()
    };
    assert!(round(None, now).await.is_empty(), "never tried");
    let got = round(Some(restored(0, 1)), now).await;
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].body["event"], "trial_failed");
    assert_eq!(got[0].body["over"], false);
    assert!(!got[0].body.to_string().contains("/home/me"));
    assert!(round(None, now + HOUR).await.is_empty(), "told once");
    let got = round(Some(restored(1, 0)), now + 2 * HOUR).await;
    assert_eq!((got.len(), &got[0].body["over"]), (1, &json!(true)));
    close(app).await;
}

#[tokio::test]
async fn what_could_not_be_tried_is_tried_the_next_day_and_told_the_third_time() {
    let folders = Folders::new("trial-untried");
    let web = Web::start().await;
    let app = app(&folders).await;
    let settings = json!({
        "channels": [{ "type": "webhook", "url": web.url("/hook") }],
        "events": ["trial_failed"], "overdue_days": 5, "language": "de"
    });
    let settings = serde_json::from_value(settings).unwrap();
    app.notices.save(settings).await.unwrap();
    let mut now = now_ms();
    let job = able(&app, 1, now).await;
    back_up(&app.store, job, &[b"one"]).await;
    let look = async |now: i64| {
        let disk = Some(Disk {
            free: 1 << 40,
            total: 1 << 41,
        });
        app.notices.look(disk, now).await.unwrap();
        app.notices.deliver(&app.outgoing, now).await.unwrap();
        web.take()
    };
    let no_room = || CommandResult::Failed {
        message: "no room for /home/me/00000.txt".into(),
        reason: None,
        warnings: Vec::new(),
    };
    for time in 1..=4 {
        assert!(next(&app, now).await, "{time}");
        answer(&app, job, no_room(), now).await;
        let kept = &app.commands.trials().await.unwrap().jobs[0];
        assert_eq!((kept.files, kept.failed), (0, 0));
        assert!(kept.message.as_deref().unwrap().starts_with("no room"));
        let got = look(now).await;
        assert_eq!(got.len(), usize::from(time == 3), "{time}");
        for got in got {
            assert_eq!(got.body["event"], "trial_failed");
            let text = got.body["text"].as_str().unwrap();
            assert!(text.contains("nicht geprüft werden"), "{text}");
            assert!(!got.body.to_string().contains("/home/me"));
        }
        assert!(!next(&app, now + DAY - HOUR).await, "not on the same day");
        now += DAY + 1;
    }
    // That a file did not come back is another thing, and told at once.
    assert!(next(&app, now).await);
    answer(&app, job, restored(0, 1), now).await;
    let got = look(now).await;
    assert_eq!(got.len(), 1);
    let text = got[0].body["text"].as_str().unwrap();
    assert!(text.contains("nicht so zurück"), "{text}");
    // It stays wrong while nobody can look, and is over with a good one.
    for _ in 0..3 {
        now += 8 * DAY;
        assert!(next(&app, now).await);
        answer(&app, job, no_room(), now).await;
        assert!(look(now).await.is_empty());
    }
    now += 2 * DAY;
    assert!(next(&app, now).await);
    answer(&app, job, restored(1, 0), now).await;
    let got = look(now).await;
    assert_eq!((got.len(), &got[0].body["over"]), (1, &json!(true)));
    assert!(!next(&app, now + 6 * DAY).await, "a week again");
    // One good one in between begins the count anew.
    for time in 0..2 {
        now += 8 * DAY;
        assert!(next(&app, now).await, "{time}");
        answer(&app, job, no_room(), now).await;
        assert!(look(now).await.is_empty());
    }
    close(app).await;
}

/// A list the disk does not read is no damage, but its job must not stand before all others for ever.
#[tokio::test]
async fn a_list_that_cannot_be_read_holds_no_other_job_up() {
    let folders = Folders::new("trial-unreadable");
    let app = app(&folders).await;
    let now = now_ms();
    let job = able(&app, 1, now).await;
    back_up(&app.store, job, &[b"one"]).await;
    let mut missing = 0;
    for page in folders.files("pages") {
        std::fs::remove_file(&page).unwrap();
        std::fs::create_dir(&page).unwrap();
        missing += 1;
    }
    assert!(missing > 0);
    let gone = able(&app, 2, now).await;
    let snapshot = back_up(&app.store, gone, &[b"two"]).await;
    sqlx::query("DELETE FROM run_pages WHERE run_id = ?")
        .bind(snapshot)
        .execute(&app.store.pool())
        .await
        .unwrap();
    let good = able(&app, 3, now).await;
    back_up(&app.store, good, &[b"three"]).await;

    assert!(!next(&app, now).await);
    assert!(!next(&app, now + HOUR).await);
    assert!(next(&app, now + 2 * HOUR).await);
    assert!(asked(&app, good).await.is_some());
    let kept = app.commands.trials().await.unwrap().jobs;
    assert_eq!(kept.len(), 2);
    for (kept, job) in kept.iter().zip([job, gone]) {
        assert_eq!((kept.job_id, kept.files, kept.failed), (job.job, 0, 0));
        let message = kept.message.as_deref().unwrap();
        assert!(!message.contains(['/', '\\']), "{message}");
    }
    close(app).await;
}

/// The device only has to go on saying that it is at it.
#[tokio::test]
async fn a_trial_that_never_ends_holds_nothing_for_ever() {
    let server = Server::start("trial-endless").await;
    let cookie = server.set_up().await;
    let app = &server.app;
    let now = now_ms();
    let job = able(app, 1, now).await;
    let other = able(app, 2, now).await;
    let first = back_up(&app.store, job, &[b"one"]).await;
    let second = back_up(&app.store, job, &[b"one", b"two"]).await;
    back_up(&app.store, other, &[b"three"]).await;
    let order = async |job: NewRun| {
        let order = app.commands.order_trial(&app.store, job.job, now);
        order.await.unwrap().id
    };
    let id = order(job).await;
    let commands = &app.commands;
    for hour in 1..24 {
        let now = now + hour * HOUR;
        commands.sign(job.device, &[id], now).await.unwrap();
        commands.tidy(now).await.unwrap();
        assert!(commands.status(id).await.unwrap().result.is_none());
    }
    let late = now + DAY;
    commands.sign(job.device, &[id], late).await.unwrap();
    commands.tidy(late).await.unwrap();
    assert!(commands.status(id).await.unwrap().result.is_some());
    assert!(commands.trials().await.unwrap().jobs.is_empty());

    // Deleting by the admin withdraws it, one at a time, several at once, and the whole job.
    let delete = async |path: String| {
        let deleted = server.web("DELETE", &path, &cookie, Value::Null).await;
        assert_eq!(deleted.status, 204, "{}", deleted.text);
    };
    let id = order(job).await;
    delete(format!("/snapshots/{second}")).await;
    let ended = commands.status(id).await.unwrap().result;
    assert_eq!(ended, Some(CommandResult::Cancelled));
    order(job).await;
    let ids = json!({ "ids": [first] });
    let deleted = server.web("POST", "/snapshots/delete", &cookie, ids).await;
    assert_eq!(deleted.body["deleted"], json!([first]), "{}", deleted.text);
    order(other).await;
    delete(format!("/jobs/{}", other.job)).await;
    server.stop().await;
}

/// Reading a whole list for one file that fits would hold up everything else that is looked after.
#[tokio::test]
async fn only_so_much_of_a_list_is_read() {
    let folders = Folders::new("trial-long");
    let app = app(&folders).await;
    let now = now_ms();
    let job = able(&app, 1, now).await;
    let pages = |contents: &[&[u8]]| {
        let mut pages = vec![home()];
        pages.extend((0..230).map(|page| vec![file(&format!("/home/me/{page:03}"), contents)]));
        pages
    };
    // Too large, all of them: the smallest seen is still something to try.
    let large = list(&app, job, pages(&[b"0123456789"])).await;
    assert_eq!(app.store.sample(large, 5, 9).await.unwrap().len(), 1);
    // Empty, as far as it was read: that proves nothing, and nobody may take it for a good trial.
    let empty = list(&app, job, pages(&[])).await;
    let picked = app.store.sample(empty, 5, 1000).await;
    assert!(
        matches!(picked, Err(StoreError::NothingToTry)),
        "{picked:?}"
    );
    assert!(!next(&app, now).await);
    let kept = &app.commands.trials().await.unwrap().jobs[0];
    assert_eq!((kept.files, kept.failed), (0, 0));
    assert!(kept.message.is_some());
    close(app).await;
}

/// The agent puts the files into a folder of its own and refuses what is too deep or too long there.
#[tokio::test]
async fn what_the_agent_could_not_place_is_not_drawn() {
    let folders = Folders::new("trial-deep");
    let app = app(&folders).await;
    let now = now_ms();
    let job = able(&app, 1, now).await;
    // `/home/me` are two names of it.
    let deep = |names: usize| format!("/home/me{}", "/d".repeat(names - 2));
    let long = |bytes: usize| {
        let path = format!("/home/me{}", format!("/{}", "x".repeat(199)).repeat(3));
        format!("{path}/{}", "x".repeat(bytes - path.len() - 1))
    };
    // With all the folders they lie in, as a list has to have them.
    let pages = |paths: &[String]| {
        let mut entries: Vec<_> = paths
            .iter()
            .map(|path| file(path, &[b"0123456789"]))
            .collect();
        for path in paths {
            for (end, _) in path.match_indices('/').skip(2) {
                entries.push(folder(&path[..end]));
            }
        }
        entries.sort_by(|a, b| hangar_backup_protocol::compare_paths(&a.path, &b.path));
        entries.dedup_by(|a, b| a.path == b.path);
        entries.retain(|entry| entry.path != "/home/me");
        vec![home(), entries]
    };
    let (deepest, longest) = (deep(100), long(800));
    let all = [
        deepest.clone(),
        format!("{deepest}e/f"),
        longest.clone(),
        long(801),
    ];
    let some = list(&app, job, pages(&all)).await;
    let mut drawn = app.store.sample(some, 5, 1000).await.unwrap();
    drawn.sort();
    assert_eq!(drawn, [deepest.clone(), longest.clone()]);
    // Also when each is larger than what a trial takes.
    let drawn = app.store.sample(some, 5, 9).await.unwrap();
    assert!(drawn[0] == deepest || drawn[0] == longest, "{drawn:?}");

    // Nothing but such files is no backup without files, which would pass as a good one.
    let none = list(&app, job, pages(&[deep(101), long(801)])).await;
    let picked = app.store.sample(none, 5, 1000).await;
    assert!(
        matches!(picked, Err(StoreError::NothingToTry)),
        "{picked:?}"
    );
    close(app).await;
}

/// Otherwise the rest would pass for the whole backup, and an empty rest for one without files.
#[tokio::test]
async fn a_list_that_misses_a_page_is_not_sampled() {
    let folders = Folders::new("trial-page-gone");
    let app = app(&folders).await;
    let job = add_job(&app.store, 1).await;
    let pages = vec![home(), vec![file("/home/me/a", &[b"0123456789"])]];
    let snapshot = list(&app, job, pages).await;
    sqlx::query("DELETE FROM run_pages WHERE run_id = ? AND page = 1")
        .bind(snapshot)
        .execute(&app.store.pool())
        .await
        .unwrap();
    let picked = app.store.sample(snapshot, 5, 1000).await;
    assert!(
        matches!(picked, Err(StoreError::PagesMissing(_))),
        "{picked:?}"
    );
    close(app).await;
}

#[tokio::test]
async fn trials_by_hand_count_once_a_day() {
    let folders = Folders::new("trial-count");
    let app = app(&folders).await;
    let now = now_ms();
    let job = able(&app, 1, now).await;
    back_up(&app.store, job, &[b"one"]).await;
    let times = async |now: i64| -> i64 {
        let failed = CommandResult::Failed {
            message: "busy".into(),
            reason: None,
            warnings: Vec::new(),
        };
        let order = app.commands.order_trial(&app.store, job.job, now);
        order.await.unwrap();
        answer(&app, job, failed, now).await;
        sqlx::query_scalar("SELECT untried_times FROM trials")
            .fetch_one(&app.store.pool())
            .await
            .unwrap()
    };
    // Each one is less than a day after the last; the days since the last that counted decide.
    for (hour, expected) in [(0, 1), (1, 1), (12, 1), (24, 2), (36, 2), (47, 2), (49, 3)] {
        assert_eq!(times(now + hour * HOUR).await, expected, "{hour}");
    }
    close(app).await;
}

#[tokio::test]
async fn a_trial_by_hand_reads_only_its_files_and_is_no_restore() {
    let server = Server::start("trial-http").await;
    let cookie = server.set_up().await;
    let invite = server.invite(&cookie).await;
    let device = server
        .agent("POST", "/enroll", "", enrollment(&invite.code))
        .await
        .body;
    let token = device["token"].as_str().unwrap();
    let web =
        async |method: &str, path: &str, body: Value| server.web(method, path, &cookie, body).await;
    let settings = json!({
        "name": "Documents", "enabled": true, "paths": ["/"], "excludes": [], "schedules": [],
        "retention": { "keep_last": null, "keep_days": null }
    });
    let jobs = format!("/devices/{}/jobs", device["device_id"]);
    let job = web("POST", &jobs, settings.clone()).await.body["id"].clone();
    let trial = format!("/jobs/{job}/trial");
    let refused = web("POST", &trial, Value::Null).await;
    assert_eq!((refused.status, refused.code()), (409, "no_backup"));
    let new = NewRun {
        device: device["device_id"].as_i64().unwrap(),
        job: job.as_i64().unwrap(),
        kind: hangar_backup_protocol::BackupKind::Full,
        trigger: hangar_backup_protocol::Trigger::Manual,
    };
    let contents: Vec<Vec<u8>> = (0..9).map(|index| vec![b'a' + index; 100]).collect();
    let contents: Vec<&[u8]> = contents.iter().map(Vec::as_slice).collect();
    let snapshot = back_up(&server.app.store, new, &contents).await;
    let refused = web("POST", &trial, Value::Null).await;
    assert_eq!((refused.status, refused.code()), (409, "unsupported"));

    let poll = |features: &str| format!("/poll?revision=0&agent_version=1&features={features}");
    server
        .agent("GET", &poll("trial"), token, Value::Null)
        .await;
    let devices = web("GET", "/devices", Value::Null).await;
    assert_eq!(devices.body[0]["can_try"], true);
    let ordered = web("POST", &trial, Value::Null).await;
    assert_eq!(
        (ordered.status, &ordered.body["result"]),
        (200, &Value::Null)
    );
    let id = ordered.body["id"].clone();
    let again = web("POST", &trial, Value::Null).await;
    assert_eq!(again.body["id"], id, "one that is open counts");

    let polled = server
        .agent("GET", &poll("trial"), token, Value::Null)
        .await;
    let command = &polled.body["commands"][0];
    assert_eq!(command["action"], "try_restore");
    assert_eq!(command["snapshot_id"], snapshot);
    assert_eq!(command["platform"], "linux");
    let paths = command["paths"].as_array().unwrap();
    assert_eq!(paths.len(), 5);

    let path = format!("/commands/{id}/entries?page=0");
    let page = server.agent("GET", &path, token, Value::Null).await;
    let mut readable = 0;
    for entry in page.body["entries"].as_array().unwrap() {
        if entry["kind"]["type"] == "file" {
            assert!(paths.contains(&entry["path"]));
            let chunk = entry["kind"]["chunks"][0]["id"].as_str().unwrap();
            let path = format!("/commands/{id}/chunks/{chunk}?page=0");
            let chunk = server.agent("GET", &path, token, Value::Null).await;
            assert_eq!((chunk.status, chunk.bytes.len()), (200, 100));
            readable += 1;
        }
    }
    assert_eq!(readable, 5);
    for content in &contents {
        let chunk = hangar_backup_protocol::ChunkId::of(content);
        let path = format!("/commands/{id}/chunks/{chunk}?page=0");
        let answer = server.agent("GET", &path, token, Value::Null).await;
        readable += usize::from(answer.status == 403);
    }
    assert_eq!(readable, 9, "the other four are closed");

    assert_eq!(web("GET", "/restores", Value::Null).await.body, json!([]));
    let one = web("GET", &format!("/restores/{id}"), Value::Null).await;
    assert_eq!(one.status, 404);

    let result = json!({
        "result": "restored", "files": 5, "bytes": 500, "kept": 0, "failed": 0, "warnings": []
    });
    let done = server
        .agent("POST", &format!("/commands/{id}/result"), token, result)
        .await;
    assert_eq!(done.status, 204, "{}", done.text);
    let told = web("GET", "/trials", Value::Null).await.body;
    assert_eq!(told["settings"], json!({ "every_days": 7 }));
    assert_eq!(told["jobs"][0]["files"], 5);
    assert_eq!(told["jobs"][0]["snapshot_id"], snapshot);
    assert!(told["jobs"][0]["finished_at"].as_i64().unwrap() < 10_000_000_000);
    assert_eq!(web("GET", "/restores", Value::Null).await.body, json!([]));
    let free = web("DELETE", &format!("/snapshots/{snapshot}"), Value::Null).await;
    assert_eq!(free.status, 204);

    for days in [json!(0), json!(366), json!(1000)] {
        let wrong = web("PUT", "/trials", json!({ "every_days": days })).await;
        assert_eq!((wrong.status, wrong.code()), (422, "trials"));
    }
    for days in [json!(1), json!(365), Value::Null] {
        let body = json!({ "every_days": days });
        assert_eq!(web("PUT", "/trials", body.clone()).await.status, 204);
        assert_eq!(
            web("GET", "/trials", Value::Null).await.body["settings"],
            body
        );
    }
    assert_eq!(web("POST", "/jobs/99/trial", Value::Null).await.status, 404);
    server.stop().await;
}
