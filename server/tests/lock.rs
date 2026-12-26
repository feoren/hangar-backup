//! The lock period: nothing and nobody deletes a backup before its time, whatever the clock of the
//! system says and whatever happens to the database. And devices whose access was taken away.

use std::collections::HashSet;
use std::fs;
use std::sync::Arc;
use std::time::Duration;

use hangar_backup_protocol::watch::NoticeEvent;
use hangar_backup_protocol::RunState;
use hangar_backup_server::app::App;
use hangar_backup_server::jobs::JobsError;
use hangar_backup_server::store::{NewRun, Store, StoreError};
use serde_json::{json, Value};
use sqlx::sqlite::SqlitePool;

mod common;
use common::backups::*;
use common::fakes::Web;
use common::{enrollment, folder_of, Answer, Server, PASSWORD};

const DAY: i64 = 24 * 60 * 60 * 1000;
/// A test takes less.
const HOUR: i64 = DAY / 24;
/// Beside the database, see `store/safeguards.rs`.
const SAFEGUARDS: &str = "safeguards";

fn now_ms() -> i64 {
    let since = std::time::UNIX_EPOCH.elapsed().unwrap();
    i64::try_from(since.as_millis()).unwrap()
}

/// Seconds since 1970 in so many days, give or take what a test takes.
#[track_caller]
fn assert_in_days(seconds: i64, days: i64) {
    let off = seconds * 1000 - (now_ms() + days * DAY);
    assert!(off.abs() < HOUR, "{off} ms off");
}

async fn sql(pool: &SqlitePool, statement: &'static str) {
    sqlx::query(statement).execute(pool).await.unwrap();
}

/// Makes a backup older by the clock of the period.
async fn older(pool: &SqlitePool, snapshot: i64, days: i64) {
    sqlx::query("UPDATE runs SET lock_ms = lock_ms - ? WHERE id = ?")
        .bind(days * DAY)
        .bind(snapshot)
        .execute(pool)
        .await
        .unwrap();
}

/// As if a shorter period had been asked for so many days earlier.
async fn asked_earlier(pool: &SqlitePool, days: i64) {
    sqlx::query("UPDATE lock_state SET lowering_from_ms = lowering_from_ms - ?")
        .bind(days * DAY)
        .execute(pool)
        .await
        .unwrap();
}

/// Until when a backup is locked, in seconds, as [`StoreError::Locked`] says.
async fn refused(store: &Store, snapshot: i64) -> i64 {
    match store.delete_snapshot(snapshot).await {
        Err(StoreError::Locked { id, until }) => {
            assert_eq!(id, snapshot);
            until
        }
        other => panic!("{other:?}"),
    }
}

async fn runs(pool: &SqlitePool) -> i64 {
    sqlx::query_scalar("SELECT COUNT(*) FROM runs WHERE has_snapshot = 1")
        .fetch_one(pool)
        .await
        .unwrap()
}

// The clock.

#[tokio::test]
async fn the_time_the_server_was_off_counts_for_a_day_at_most() {
    let folders = Folders::new("lock-clock-off");
    let store = folders.open().await.unwrap();
    let before = store.lock_clock().now_ms();
    store.close().await;
    for (off, counted) in [(0, 0), (DAY / 2, DAY / 2), (30 * DAY, DAY), (-30 * DAY, 0)] {
        let pool = connect(&folders.data().join(DATABASE)).await;
        sqlx::query("UPDATE lock_state SET clock_ms = ?, saved_wall_ms = ?")
            .bind(before)
            .bind(now_ms() - off)
            .execute(&pool)
            .await
            .unwrap();
        pool.close().await;
        // The second start must not count the same time again.
        for _ in 0..2 {
            let store = folders.open().await.unwrap();
            let gone = store.lock_clock().now_ms() - before;
            assert!((counted..counted + HOUR).contains(&gone), "{off}: {gone}");
            store.close().await;
        }
    }
}

#[tokio::test]
async fn the_clock_of_the_system_does_not_move_the_period() {
    let folders = Folders::new("lock-clock-jump");
    let store = folders.open().await.unwrap();
    let pool = store.pool();
    let saved = || async {
        sqlx::query_as::<_, (i64, Option<i64>)>("SELECT clock_ms, jumped_ms FROM lock_state")
            .fetch_one(&pool)
            .await
            .unwrap()
    };
    let (before, _) = saved().await;
    store.keep_lock_clock(now_ms() + DAY / 2).await.unwrap();
    assert_eq!(saved().await.1, None, "half a day is no jump");
    store.keep_lock_clock(now_ms() + 400 * DAY).await.unwrap();
    let (after, jumped) = saved().await;
    assert!((before..before + HOUR).contains(&after));
    assert_eq!(jumped, Some(after));
    // Back again: neither the clock nor what is saved goes back.
    store.keep_lock_clock(now_ms()).await.unwrap();
    assert!(saved().await.0 >= after);
    store.close().await;
}

/// The server was started with a clock that was far ahead, so what it had saved must not run away.
#[tokio::test]
async fn a_start_with_a_wrong_clock_frees_nothing() {
    let folders = Folders::new("lock-clock-start");
    let store = folders.open().await.unwrap();
    let job = add_job(&store, 1).await;
    let snapshot = back_up(&store, job, &[b"one"]).await;
    store.set_lock(Some(30)).await.unwrap();
    sql(&store.pool(), "UPDATE lock_state SET saved_wall_ms = 5").await;
    store.close().await;
    let store = folders.open().await.unwrap();
    assert_in_days(refused(&store, snapshot).await, 29);
    store.close().await;
}

// The tables.

#[tokio::test]
async fn backups_from_before_are_never_freed_before_their_age() {
    let folders = Folders::new("lock-migration");
    fs::create_dir_all(folders.data()).unwrap();
    let path = folders.data().join(DATABASE);
    fs::write(&path, b"").unwrap();
    let pool = connect(&path).await;
    let mut before = sqlx::migrate!("./migrations");
    before.migrations = before
        .iter()
        .filter(|one| one.version < 16)
        .cloned()
        .collect();
    before.run(&pool).await.unwrap();
    let now = now_ms();
    sqlx::query(
        "INSERT INTO devices (id, name, platform, os_version, agent_version, token_hash,
           enrolled_ms, last_seen_ms)
         VALUES (7, 'Laptop', 'linux', '13', '0.1.0', zeroblob(32), 5, ?)",
    )
    .bind(now)
    .execute(&pool)
    .await
    .unwrap();
    sql(
        &pool,
        "INSERT INTO jobs (id, device_id, settings) VALUES (3, 7, '{}')",
    )
    .await;
    // One finished in the future: the clock was wrong then. One without a time.
    let finished = [
        Some(now - 10 * DAY),
        Some(now - 40 * DAY),
        Some(now + 90 * DAY),
        None,
    ];
    for (id, finished) in (1..).zip(finished) {
        sqlx::query(
            "INSERT INTO runs (id, device_id, job_id, kind, started_by, state, started_ms, sign_ms,
               finished_ms, has_snapshot, pages)
             VALUES (?, 7, 3, 'full', 'schedule', 'succeeded', 1, 2, ?, 1, 0)",
        )
        .bind(id)
        .bind(finished)
        .execute(&pool)
        .await
        .unwrap();
    }
    pool.close().await;

    let store = folders.open().await.unwrap();
    assert_eq!(store.lock_status().await.unwrap().locked, 0, "off at first");
    let status = store.set_lock(Some(30)).await.unwrap();
    assert_eq!((status.days, status.locked), (Some(30), 3));
    assert_in_days(refused(&store, 1).await, 20);
    assert_in_days(refused(&store, 3).await, 30);
    assert_in_days(refused(&store, 4).await, 30);
    store.delete_snapshot(2).await.unwrap();
    store.close().await;
}

/// The system had a clock far ahead when the new version came.
#[tokio::test]
async fn the_clock_begins_close_to_what_happened_last() {
    let folders = Folders::new("lock-migration-ahead");
    fs::create_dir_all(folders.data()).unwrap();
    let path = folders.data().join(DATABASE);
    fs::write(&path, b"").unwrap();
    let pool = connect(&path).await;
    let mut before = sqlx::migrate!("./migrations");
    before.migrations = before
        .iter()
        .filter(|one| one.version < 16)
        .cloned()
        .collect();
    before.run(&pool).await.unwrap();
    let last = now_ms() - 300 * DAY;
    sqlx::query(
        "INSERT INTO devices (name, platform, os_version, agent_version, token_hash, enrolled_ms,
           last_seen_ms) VALUES ('Laptop', 'linux', '13', '0.1.0', zeroblob(32), 5, ?)",
    )
    .bind(last)
    .execute(&pool)
    .await
    .unwrap();
    pool.close().await;
    let store = folders.open().await.unwrap();
    let ahead = store.lock_clock().now_ms() - last;
    assert!((DAY..DAY + HOUR).contains(&ahead), "{ahead}");
    store.close().await;
}

/// The trigger asks the view for each run that goes, so it must not read all of them each time.
#[tokio::test]
async fn one_backup_is_looked_up_by_its_number() {
    let folders = Folders::new("lock-plan");
    let store = folders.open().await.unwrap();
    let plan: Vec<(i64, i64, i64, String)> = sqlx::query_as(
        "EXPLAIN QUERY PLAN SELECT 1 FROM snapshot_locks CROSS JOIN lock_state
         WHERE run_id = 5 AND until_ms > clock_ms",
    )
    .fetch_all(&store.pool())
    .await
    .unwrap();
    let runs: Vec<&String> = plan
        .iter()
        .map(|row| &row.3)
        .filter(|step| step.contains("runs"))
        .collect();
    assert_eq!(runs.len(), 1, "{plan:?}");
    assert!(runs[0].starts_with("SEARCH"), "{plan:?}");
    store.close().await;
}

// Every way a backup goes.

#[tokio::test]
async fn a_locked_backup_goes_no_way_at_all() {
    let folders = Folders::new("lock-ways");
    let app = app(&folders).await;
    let store = &app.store;
    let pool = store.pool();
    let job = add_job(store, 1).await;
    let mut snapshots = Vec::new();
    for content in [&b"one"[..], b"two", b"three", b"four"] {
        snapshots.push(back_up(store, job, &[content]).await);
    }
    store.set_lock(Some(30)).await.unwrap();
    older(&pool, snapshots[0], 31).await;

    // Alone, several, with the job, with the device.
    assert_in_days(refused(store, snapshots[1]).await, 30);
    let deleted = store.delete_snapshots(&snapshots[1..3]).await.unwrap();
    assert!(deleted.deleted.is_empty());
    assert_eq!(
        json!(deleted.refused),
        json!([{ "id": snapshots[1], "reason": "locked" }, { "id": snapshots[2], "reason": "locked" }])
    );
    match app.jobs.remove(job.job).await {
        Err(JobsError::Locked { until }) => assert_in_days(until, 30),
        other => panic!("{other:?}"),
    }
    assert!(app.devices.remove(job.device).await.is_err());

    // Whoever forgot to ask, also through a foreign key.
    for statement in [
        "DELETE FROM runs",
        "DELETE FROM jobs",
        "DELETE FROM devices",
        "UPDATE runs SET has_snapshot = 0",
    ] {
        let error = sqlx::query(statement).execute(&pool).await.unwrap_err();
        assert!(error.to_string().contains("locked"), "{statement}: {error}");
    }
    assert_eq!(runs(&pool).await, 4);

    // The rule takes the one that is old enough and leaves the others.
    keep_last(&app, job.job, 1).await;
    age(&app, job.job, 60).await;
    app.clean().await;
    assert_eq!(left(&app).await, snapshots[1..]);
    done(store.sweep().await.unwrap());
    for (snapshot, content) in snapshots
        .iter()
        .zip([&b"one"[..], b"two", b"three"])
        .skip(1)
    {
        assert_eq!(read_back(store, *snapshot).await, [content]);
    }

    // Once all are old enough, all of it goes.
    for snapshot in &snapshots[1..] {
        older(&pool, *snapshot, 31).await;
    }
    app.clean().await;
    assert!(
        !left(&app).await.contains(&snapshots[1]),
        "the rule waited for it"
    );
    store.delete_snapshot(snapshots[3]).await.unwrap();
    app.devices.remove(job.device).await.unwrap();
    assert_eq!(runs(&pool).await, 0);
    drop(pool);
    close(app).await;
}

#[tokio::test]
async fn what_broken_runs_left_behind_still_goes() {
    let folders = Folders::new("lock-broken");
    let app = app(&folders).await;
    let store = &app.store;
    let job = add_job(store, 1).await;
    store.set_lock(Some(365)).await.unwrap();
    let broken = start(store, job).await;
    put(store, broken, b"half").await.unwrap();
    store.put_page(broken, 0, home()).await.unwrap();
    store
        .finish_run(broken, end(RunState::Failed, 1))
        .await
        .unwrap();
    let good = back_up(store, job, &[b"whole"]).await;
    store.forget_broken(now_ms() + DAY).await.unwrap();
    assert_eq!(done(store.sweep().await.unwrap()).0, 1);
    assert_eq!(read_back(store, good).await, [b"whole"]);
    // A job without a backup is nothing to lock.
    let empty = add_job(store, 2).await;
    app.jobs.remove(empty.job).await.unwrap();
    app.devices.remove(empty.device).await.unwrap();
    close(app).await;
}

/// The run ends while somebody turns the period on: it is locked from its end on either way.
#[tokio::test]
async fn a_backup_is_locked_from_its_end_on() {
    let folders = Folders::new("lock-end");
    let store = folders.open().await.unwrap();
    let job = add_job(&store, 1).await;
    let run = start(&store, job).await;
    sql(&store.pool(), "UPDATE runs SET started_ms = 5, sign_ms = 5").await;
    store.set_lock(Some(1)).await.unwrap();
    store.put_page(run, 0, home()).await.unwrap();
    store
        .finish_run(run, end(RunState::Warnings, 1))
        .await
        .unwrap();
    assert_in_days(refused(&store, run.run).await, 1);
    store.close().await;
}

// The database is lost or older.

#[tokio::test]
async fn an_older_database_does_not_shorten_the_period() {
    let folders = Folders::new("lock-older");
    let store = folders.open().await.unwrap();
    let job = add_job(&store, 1).await;
    let snapshot = back_up(&store, job, &[b"one"]).await;
    store.close().await;
    let database = folders.data().join(DATABASE);
    let copy = fs::read(&database).unwrap();

    let store = folders.open().await.unwrap();
    store.set_lock(Some(30)).await.unwrap();
    store.close().await;
    let locked = fs::read(&database).unwrap();
    fs::write(&database, &copy).unwrap();
    let store = folders.open().await.unwrap();
    assert_eq!(store.lock_status().await.unwrap().days, Some(30));
    refused(&store, snapshot).await;
    // Turning it off was asked for, but the copy put back is from before: it was never asked for.
    assert!(store.set_lock(None).await.unwrap().lowering.is_some());
    store.close().await;
    fs::write(&database, &locked).unwrap();
    let store = folders.open().await.unwrap();
    let status = store.lock_status().await.unwrap();
    assert_eq!((status.days, status.lowering), (Some(30), None));

    // One from a time with a longer period is on the safe side by itself.
    store.close().await;
    fs::remove_file(folders.data().join(SAFEGUARDS)).unwrap();
    let store = folders.open().await.unwrap();
    assert_eq!(store.lock_status().await.unwrap().days, Some(30));
    assert!(folders.data().join(SAFEGUARDS).exists(), "written again");
    store.close().await;
}

#[tokio::test]
async fn a_rebuilt_database_keeps_the_period_and_who_lost_the_access() {
    let folders = Folders::new("lock-rebuild");
    let store = folders.open().await.unwrap();
    let jobs = [add_job(&store, 1).await, add_job(&store, 2).await];
    let snapshots = [
        back_up(&store, jobs[0], &[b"one"]).await,
        back_up(&store, jobs[1], &[b"two"]).await,
    ];
    store.set_lock(Some(30)).await.unwrap();
    store.detach(jobs[1].device).await.unwrap();
    store.close().await;
    for file in ["", "-wal", "-shm"] {
        let _ = fs::remove_file(folders.data().join(format!("{DATABASE}{file}")));
    }
    let rebuilt = Store::rebuild(&folders.data(), &folders.config())
        .await
        .unwrap();
    assert_eq!((rebuilt.snapshots, rebuilt.lock_days), (2, Some(30)));
    assert_eq!(rebuilt.devices.len(), 1);

    let app = app(&folders).await;
    for snapshot in snapshots {
        assert_in_days(refused(&app.store, snapshot).await, 30);
    }
    let devices = app.devices.list(now_ms()).await.unwrap();
    let detached: Vec<bool> = devices.iter().map(|device| device.detached).collect();
    assert_eq!(detached, [false, true]);
    let jobs = app.jobs.list().await.unwrap();
    let on: Vec<bool> = jobs.iter().map(|job| job.settings.enabled).collect();
    assert_eq!(on, [true, false]);
    assert_eq!(read_back(&app.store, snapshots[1]).await, [b"two"]);
    close(app).await;
}

// Notices.

#[tokio::test]
async fn both_events_are_told_at_once_also_with_settings_from_before() {
    let folders = Folders::new("lock-notices");
    let web = Web::start().await;
    let app = app(&folders).await;
    let hook = json!([{ "type": "webhook", "url": web.url("/hook") }]);
    assert!(app.notices.settings().await.unwrap().events.len() == 28);
    let settings = json!({
        "channels": hook, "events": ["disk_low"], "overdue_days": 5, "language": "de"
    });
    let mut settings: hangar_backup_protocol::watch::NoticeSettings =
        serde_json::from_value(settings).unwrap();
    app.notices.save(settings.clone()).await.unwrap();
    assert_eq!(
        app.notices.settings().await.unwrap().events,
        [NoticeEvent::DiskLow],
        "left out on purpose"
    );
    // As an earlier version saved them.
    let pool = app.store.pool();
    sql(&pool, "DELETE FROM meta WHERE key = 'notices_know_lock'").await;
    settings = app.notices.settings().await.unwrap();
    assert_eq!(
        settings.events,
        [
            NoticeEvent::DiskLow,
            NoticeEvent::LockLowering,
            NoticeEvent::LockRaised,
            NoticeEvent::ClockJumped
        ]
    );
    // The one that came later is told by itself: here it was left out on purpose.
    sql(&pool, "DELETE FROM meta WHERE key = 'notices_know_rescue'").await;
    settings = app.notices.settings().await.unwrap();
    assert_eq!(settings.events.last(), Some(&NoticeEvent::RescueUsed));
    assert_eq!(settings.events.len(), 6);
    sql(&pool, "DELETE FROM meta WHERE key = 'notices_know_access'").await;
    let events = app.notices.settings().await.unwrap().events;
    assert_eq!(
        events[6..],
        [
            NoticeEvent::PasswordKnown,
            NoticeEvent::MemberAdded,
            NoticeEvent::BackupsDeleted,
            NoticeEvent::CopyWeakened
        ]
    );
    sql(
        &pool,
        "DELETE FROM meta WHERE key = 'notices_know_weakened'",
    )
    .await;
    let events = app.notices.settings().await.unwrap().events;
    assert_eq!(
        events[10..],
        [NoticeEvent::BackupsWeakened, NoticeEvent::MemberAccess]
    );
    sql(&pool, "DELETE FROM meta WHERE key = 'notices_know_shares'").await;
    let events = app.notices.settings().await.unwrap().events;
    assert_eq!(events[12..], [NoticeEvent::ShareCreated]);

    let told = async |app: &Arc<App>| -> Vec<(String, bool)> {
        app.notices.look(None, now_ms()).await.unwrap();
        app.notices.deliver(&app.outgoing, now_ms()).await.unwrap();
        let got = web.take().into_iter().map(|got| {
            assert!(got.body["title"].as_str() != Some(""), "{}", got.body);
            let event = got.body["event"].as_str().unwrap().to_owned();
            (event, got.body["over"].as_bool().unwrap())
        });
        got.collect()
    };
    let one = |event: &str, over| vec![(event.to_owned(), over)];
    app.store.set_lock(Some(30)).await.unwrap();
    assert_eq!(told(&app).await, one("lock_raised", false));
    assert!(told(&app).await.is_empty(), "it does not end with a word");
    app.store.set_lock(Some(30)).await.unwrap();
    assert!(told(&app).await.is_empty(), "the same again");
    app.store.set_lock(Some(7)).await.unwrap();
    assert_eq!(told(&app).await, one("lock_lowering", false));
    app.store.set_lock(Some(7)).await.unwrap();
    assert!(told(&app).await.is_empty(), "the same again");
    // Another request is news, right after the first.
    app.store.set_lock(None).await.unwrap();
    assert_eq!(told(&app).await, one("lock_lowering", false));
    app.store.withdraw_lowering().await.unwrap();
    assert_eq!(told(&app).await, one("lock_lowering", true));

    app.store.keep_lock_clock(now_ms() - 3 * DAY).await.unwrap();
    assert_eq!(told(&app).await, one("clock_jumped", false));
    assert!(told(&app).await.is_empty());
    sql(
        &pool,
        "UPDATE lock_state SET jumped_ms = jumped_ms - 90000000",
    )
    .await;
    assert!(told(&app).await.is_empty(), "it does not end with a word");
    drop(pool);
    close(app).await;
}

/// Whoever has the session of the admin for a moment first makes the server silent, and then does
/// what the notices would have told.
#[tokio::test]
async fn a_channel_that_goes_is_told_so_and_gets_what_is_left_about_the_period() {
    let folders = Folders::new("lock-farewell");
    let web = Web::start().await;
    let app = app(&folders).await;
    let hook = |path: &str| json!({ "type": "webhook", "url": web.url(path) });
    let settings = |channels: Value, events: Value| {
        serde_json::from_value::<hangar_backup_protocol::watch::NoticeSettings>(json!({
            "channels": channels, "events": events, "overdue_days": 5, "language": "en"
        }))
        .unwrap()
    };
    let events = json!(["lock_lowering", "lock_raised", "rescue_code"]);
    let sent = async || -> Vec<(String, String)> {
        app.notices.deliver(&app.outgoing, now_ms()).await.unwrap();
        let got = web.take().into_iter();
        let mut got: Vec<_> = got
            .map(|got| (got.path, got.body["event"].as_str().unwrap().to_owned()))
            .collect();
        // The channels are sent to side by side; one of them in order.
        got.sort_by(|one, other| one.0.cmp(&other.0));
        got
    };
    let all = |told: &[(&str, &str)]| -> Vec<(String, String)> {
        let told = told.iter();
        told.map(|(path, event)| ((*path).to_owned(), (*event).to_owned()))
            .collect()
    };
    let both = json!([hook("/one"), hook("/two")]);
    app.notices
        .save(settings(both.clone(), events.clone()))
        .await
        .unwrap();
    assert!(sent().await.is_empty(), "a new channel is no reason");

    // One notice waits already, and one is not even noted: both still go to the channel that goes.
    app.store.set_lock(Some(30)).await.unwrap();
    app.notices.look(None, now_ms()).await.unwrap();
    app.store.set_lock(Some(7)).await.unwrap();
    let only = json!([hook("/two")]);
    app.notices
        .save(settings(only.clone(), events.clone()))
        .await
        .unwrap();
    assert_eq!(
        sent().await,
        all(&[
            ("/one", "lock_raised"),
            ("/one", "lock_lowering"),
            ("/one", "notices_changed"),
            ("/two", "lock_raised"),
        ])
    );
    app.notices.look(None, now_ms()).await.unwrap();
    assert_eq!(sent().await, all(&[("/two", "lock_lowering")]));

    // Turned off for a channel that stays.
    let fewer = json!(["lock_raised", "disk_low"]);
    app.notices
        .save(settings(only.clone(), fewer.clone()))
        .await
        .unwrap();
    app.store.set_lock(None).await.unwrap();
    app.notices.look(None, now_ms()).await.unwrap();
    assert_eq!(sent().await, all(&[("/two", "notices_changed")]));
    // The same again, or something else, is no reason.
    app.notices
        .save(settings(only, fewer.clone()))
        .await
        .unwrap();
    let mut other = settings(both, fewer.clone());
    other.language = "de".to_owned();
    app.notices.save(other).await.unwrap();
    assert!(sent().await.is_empty());

    // Whoever gave a channel another key wanted it to fail.
    let ntfy = |token: &str| json!([{ "type": "ntfy", "url": web.url("/ntfy"), "topic": "t", "token": token }]);
    app.notices
        .save(settings(ntfy("right"), fewer.clone()))
        .await
        .unwrap();
    app.notices.deliver(&app.outgoing, now_ms()).await.unwrap();
    assert_eq!(web.take().len(), 2);
    app.notices
        .save(settings(ntfy("wrong"), fewer.clone()))
        .await
        .unwrap();
    app.notices.save(settings(json!([]), fewer)).await.unwrap();
    app.notices.deliver(&app.outgoing, now_ms()).await.unwrap();
    let with: Vec<_> = web
        .take()
        .into_iter()
        .map(|got| got.authorization)
        .collect();
    let with: HashSet<_> = with.into_iter().flatten().collect();
    let keys = ["Bearer right", "Bearer wrong"].map(str::to_owned);
    assert_eq!(with, HashSet::from(keys));

    // Tried again as any other, and the channels themselves can only be asked for as they are now.
    assert!(app.notices.settings().await.unwrap().channels.is_empty());
    let waiting: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM notice_outbox")
        .fetch_one(&app.store.pool())
        .await
        .unwrap();
    assert_eq!(waiting, 0);
    close(app).await;
}

// Over HTTP.

struct Setup {
    server: Server,
    cookie: String,
    token: String,
    job: NewRun,
}

impl Setup {
    async fn new(test: &str) -> Self {
        Self::with(Server::start(test).await).await
    }

    async fn with(server: Server) -> Self {
        let cookie = server.set_up().await;
        let body = enrollment(&server.invite(&cookie).await.code);
        let enrolled = server.agent("POST", "/enroll", "", body).await.body;
        let device = enrolled["device_id"].as_i64().unwrap();
        let settings = json!({
            "name": "Documents", "enabled": true, "method": "incremental", "paths": ["/"],
            "excludes": [],
            "schedules": [{ "kind": "incremental", "weekdays": [0, 1, 2, 3, 4, 5, 6], "minute": 60 }],
            "retention": { "keep_last": null, "keep_days": null }
        });
        let made = server
            .web(
                "POST",
                &format!("/devices/{device}/jobs"),
                &cookie,
                settings,
            )
            .await;
        Self {
            token: enrolled["token"].as_str().unwrap().to_owned(),
            job: NewRun {
                device,
                job: made.body["id"].as_i64().expect(&made.text),
                kind: hangar_backup_protocol::BackupKind::Full,
                trigger: hangar_backup_protocol::Trigger::Manual,
            },
            server,
            cookie,
        }
    }

    fn store(&self) -> &Store {
        &self.server.app.store
    }

    async fn web(&self, method: &str, path: &str, body: Value) -> Answer {
        self.server.web(method, path, &self.cookie, body).await
    }

    /// A longer period needs the password.
    async fn lock(&self, mut body: Value) -> Answer {
        body["password"] = json!(PASSWORD);
        self.web("PUT", "/lock", body).await
    }

    async fn poll(&self) -> Answer {
        let path = "/poll?revision=0&agent_version=0.1.0&features=restore,browse,no_links";
        self.server
            .agent("GET", path, &self.token, Value::Null)
            .await
    }

    async fn device(&self) -> Value {
        let devices = self.web("GET", "/devices", Value::Null).await;
        let mut devices = devices.body.as_array().unwrap().clone();
        devices.retain(|device| device["id"] == self.job.device);
        devices.remove(0)
    }
}

/// 409 `locked`, and until when.
#[track_caller]
fn assert_locked(answer: &Answer, days: i64) {
    assert_eq!(
        (answer.status, answer.code()),
        (409, "locked"),
        "{}",
        answer.text
    );
    assert_in_days(answer.body["until"].as_i64().unwrap(), days);
}

#[tokio::test]
async fn the_period_is_set_raised_lowered_and_withdrawn() {
    let test = Setup::new("lock-http").await;
    let lock = async |body: Value| test.lock(body).await;
    let shown = async || test.web("GET", "/lock", Value::Null).await.body;
    let off = json!({ "days": null, "lowering": null, "locked": 0 });
    assert_eq!(shown().await, off);
    let nobody = test.server.web("GET", "/lock", "", Value::Null).await;
    assert_eq!(nobody.status, 401);
    let snapshot = back_up(test.store(), test.job, &[b"one"]).await;
    let run = async || {
        let runs = test.web("GET", "/runs", Value::Null).await.body;
        runs[0].clone()
    };
    assert_eq!(run().await["locked_until"], Value::Null);

    for days in [0, 366, 70_000, -1] {
        let answer = lock(json!({ "days": days })).await;
        assert_eq!(answer.status, 422, "{days}: {}", answer.text);
    }
    assert_eq!(lock(json!({ "days": 366 })).await.code(), "lock");
    let answer = lock(json!({ "days": 30 })).await;
    assert_eq!((answer.status, &answer.body["locked"]), (200, &json!(1)));
    assert_in_days(run().await["locked_until"].as_i64().unwrap(), 30);

    let delete = async |path: String| test.web("DELETE", &path, Value::Null).await;
    assert_locked(&delete(format!("/snapshots/{snapshot}")).await, 30);
    assert_locked(&delete(format!("/jobs/{}", test.job.job)).await, 30);
    assert_locked(&delete(format!("/devices/{}", test.job.device)).await, 30);
    let ids = json!({ "ids": [snapshot] });
    let several = test.web("POST", "/snapshots/delete", ids).await;
    assert_eq!(
        (several.status, several.body),
        (
            200,
            json!({ "deleted": [], "refused": [{ "id": snapshot, "reason": "locked" }] })
        )
    );
    // Raising it holds for those that are there.
    lock(json!({ "days": 60 })).await;
    assert_locked(&delete(format!("/snapshots/{snapshot}")).await, 60);

    // Lowering waits for the present period.
    let lowered = lock(json!({ "days": 7 })).await.body;
    assert_eq!(
        (&lowered["days"], &lowered["lowering"]["days"]),
        (&json!(60), &json!(7))
    );
    assert_in_days(lowered["lowering"]["from"].as_i64().unwrap(), 60);
    assert_eq!(lowered["locked"], 1);
    assert_locked(&delete(format!("/snapshots/{snapshot}")).await, 60);
    // Another request after half of it begins to wait anew; the same one goes on.
    let pool = test.store().pool();
    asked_earlier(&pool, 30).await;
    let same = lock(json!({ "days": 7 })).await.body;
    assert_in_days(same["lowering"]["from"].as_i64().unwrap(), 30);
    let other = lock(json!({ "days": null })).await.body;
    assert_eq!(other["lowering"]["days"], Value::Null);
    assert_in_days(other["lowering"]["from"].as_i64().unwrap(), 60);

    for _ in 0..2 {
        let withdrawn = delete("/lock/lowering".to_owned()).await;
        assert_eq!(withdrawn.status, 204);
        assert_eq!(shown().await["lowering"], Value::Null);
    }
    assert_locked(&delete(format!("/snapshots/{snapshot}")).await, 60);

    // Once it has waited long enough it is in force, before anybody noted it, and after.
    lock(json!({ "days": null })).await;
    asked_earlier(&pool, 61).await;
    assert_eq!(shown().await, off);
    test.store().keep_lock_clock(now_ms()).await.unwrap();
    assert_eq!(shown().await, off);
    assert_eq!(run().await["locked_until"], Value::Null);
    assert_eq!(delete(format!("/snapshots/{snapshot}")).await.status, 204);
    drop(pool);
    test.server.stop().await;
}

#[tokio::test]
async fn a_device_without_access_keeps_its_backups_and_gets_nothing() {
    let server = Server::start_changed("lock-detach", |app| {
        app.poll_hold = Duration::from_secs(60);
    })
    .await;
    let test = Setup::with(server).await;
    let snapshot = back_up(test.store(), test.job, &[b"one"]).await;
    let first = test.poll().await;
    assert_eq!(first.status, 200, "{}", first.text);
    let device = test.device().await;
    assert_eq!(
        (&device["detached"], &device["can_no_links"]),
        (&json!(false), &json!(true))
    );
    let revision = first.body["config"]["revision"].as_i64().unwrap();
    let running = start(test.store(), test.job).await;

    let path = format!("/devices/{}/access", test.job.device);
    let held =
        format!("/poll?revision={revision}&agent_version=0.1.0&features=restore,browse,no_links");
    let begin = std::time::Instant::now();
    let (held, answer) = tokio::join!(
        test.server.agent("GET", &held, &test.token, Value::Null),
        async {
            // Long enough for the poll to be waiting.
            tokio::time::sleep(Duration::from_millis(500)).await;
            test.web("DELETE", &path, Value::Null).await
        }
    );
    assert_eq!(answer.status, 204, "{}", answer.text);
    assert_eq!(held.status, 401, "{}", held.text);
    assert!(begin.elapsed() < Duration::from_secs(30));
    assert_eq!(test.poll().await.status, 401);
    let again = test.web("DELETE", &path, Value::Null).await;
    assert_eq!(again.status, 204);
    let nobody = test.web("DELETE", "/devices/999/access", Value::Null).await;
    assert_eq!(nobody.status, 404);

    let device = test.device().await;
    assert_eq!(
        (&device["detached"], &device["online"]),
        (&json!(true), &json!(false))
    );
    let state: String = sqlx::query_scalar("SELECT state FROM runs WHERE id = ?")
        .bind(running.run)
        .fetch_one(&test.store().pool())
        .await
        .unwrap();
    assert_eq!(state, "cancelled");
    let jobs = test.web("GET", "/jobs", Value::Null).await.body;
    assert_eq!(jobs[0]["enabled"], false, "{jobs}");

    // Nothing for it: no run, no restore, no job.
    let order = json!({
        "paths": ["/home"], "target": { "type": "original" }, "existing": "keep"
    });
    let restore = format!("/snapshots/{snapshot}/restore");
    let refused = test.web("POST", &restore, order.clone()).await;
    assert_eq!(
        (refused.status, refused.code()),
        (409, "detached"),
        "{}",
        refused.text
    );
    let run = format!("/jobs/{}/run", test.job.job);
    let refused = test.web("POST", &run, json!({ "kind": "full" })).await;
    assert_eq!(
        (refused.status, refused.code()),
        (409, "detached"),
        "{}",
        refused.text
    );

    // Its backup is all there: to look at, and for another computer.
    assert_eq!(read_back(test.store(), snapshot).await, [b"one"]);
    let body = enrollment(&test.server.invite(&test.cookie).await.code);
    let other = test.server.agent("POST", "/enroll", "", body).await.body;
    let token = other["token"].as_str().unwrap();
    let mut order = order;
    order["device_id"] = other["device_id"].clone();
    order["target"] = json!({ "type": "folder", "path": "/restored" });
    let (_, ordered) = tokio::join!(
        test.server.agent(
            "GET",
            "/poll?revision=-1&agent_version=0.1.0&features=restore",
            token,
            Value::Null
        ),
        async { test.web("POST", &restore, order).await }
    );
    assert_eq!(ordered.status, 200, "{}", ordered.text);
    test.server.stop().await;
}

#[tokio::test]
async fn nobody_is_told_that_a_detached_device_is_overdue() {
    let folders = Folders::new("lock-overdue");
    let web = Web::start().await;
    let app = app(&folders).await;
    let hook = json!([{ "type": "webhook", "url": web.url("/hook") }]);
    let settings = json!({
        "channels": hook, "events": ["backup_overdue"], "overdue_days": 5, "language": "en"
    });
    let settings = serde_json::from_value(settings).unwrap();
    app.notices.save(settings).await.unwrap();
    let jobs = [add_job(&app.store, 1).await, add_job(&app.store, 2).await];
    sql(
        &app.store.pool(),
        r#"UPDATE jobs SET scheduled_ms = 5, settings = json_set(settings, '$.schedules',
             json('[{"kind":"incremental","weekdays":[0,1,2,3,4,5,6],"minute":60}]'))"#,
    )
    .await;
    app.detach(jobs[0].device, now_ms()).await.unwrap();
    app.notices.look(None, now_ms()).await.unwrap();
    app.notices.deliver(&app.outgoing, now_ms()).await.unwrap();
    assert_eq!(web.take().len(), 1, "only the other one");
    close(app).await;
}

/// A trial reads the backup. It goes on when the backup stays anyway.
#[tokio::test]
async fn asking_to_delete_a_locked_backup_disturbs_nothing() {
    let test = Setup::new("lock-trial").await;
    let snapshot = back_up(test.store(), test.job, &[b"one"]).await;
    test.store().set_lock(Some(30)).await.unwrap();
    let pool = test.store().pool();
    sqlx::query(
        "INSERT INTO commands (id, device_id, action, snapshot_id, trial, created_ms)
         VALUES (4, ?, x'02', ?, 1, ?)",
    )
    .bind(test.job.device)
    .bind(snapshot)
    .bind(now_ms())
    .execute(&pool)
    .await
    .unwrap();
    let ids = json!({ "ids": [snapshot] });
    test.web("POST", "/snapshots/delete", ids).await;
    for path in [
        format!("/snapshots/{snapshot}"),
        format!("/jobs/{}", test.job.job),
        format!("/devices/{}", test.job.device),
    ] {
        assert_locked(&test.web("DELETE", &path, Value::Null).await, 30);
    }
    let waiting: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM commands WHERE answered_ms IS NULL")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(waiting, 1);
    let data = folder_of("lock-trial").join("data");
    assert!(data.join(SAFEGUARDS).exists());
    drop(pool);
    test.server.stop().await;
}

#[tokio::test]
async fn the_list_of_what_happened_tells_of_the_period_and_of_access_taken_away() {
    let test = Setup::new("lock-activity").await;
    let snapshot = back_up(test.store(), test.job, &[b"one"]).await;
    let removed = test
        .web("DELETE", &format!("/snapshots/{snapshot}"), Value::Null)
        .await;
    assert_eq!(removed.status, 204, "{}", removed.text);
    // Asking for the same again is nothing new.
    for days in [30, 30, 7, 7, 60, 7] {
        let answer = test.lock(json!({ "days": days })).await;
        assert_eq!(answer.status, 200, "{}", answer.text);
    }
    let access = format!("/devices/{}/access", test.job.device);
    for path in ["/lock/lowering", "/lock/lowering", &access, &access] {
        let answer = test.web("DELETE", path, Value::Null).await;
        assert_eq!(answer.status, 204, "{}", answer.text);
    }
    let found = test.web("GET", "/activity", Value::Null).await.body;
    let found: Vec<(&str, &Value)> = found
        .as_array()
        .unwrap()
        .iter()
        .rev()
        .map(|entry| (entry["deed"].as_str().unwrap(), &entry["about"]))
        .filter(|(deed, _)| *deed != "signed_in")
        .collect();
    let device = &test.device().await["name"];
    let none = &Value::Null;
    assert_eq!(
        found,
        [
            ("device_invited", none),
            ("device_added", device),
            ("backups_deleted", device),
            ("lock_raised", none),
            ("lock_lowering", none),
            ("lock_raised", none),
            ("lock_lowering", none),
            ("lock_lowering_withdrawn", none),
            ("device_detached", device),
        ]
    );
    test.server.stop().await;
}

/// A longer period cannot be taken back for as long as it is, so a session that somebody left open
/// is not enough for it.
#[tokio::test]
async fn a_longer_period_needs_the_password_and_the_code() {
    let test = Setup::new("lock-password").await;
    let ask = async |body: Value| {
        let answer = test.web("PUT", "/lock", body).await;
        let code = match answer.status {
            200 => "",
            _ => answer.code(),
        };
        (answer.status, code.to_owned())
    };
    let is = |status: u16, code: &str| (status, code.to_owned());
    for body in [
        json!({ "days": 365 }),
        json!({ "days": 365, "password": "wrong one" }),
    ] {
        assert_eq!(ask(body).await, is(403, "wrong_password"));
    }
    let shown = test.web("GET", "/lock", Value::Null).await.body;
    assert_eq!(shown["days"], Value::Null);
    let right = |days: u16| json!({ "days": days, "password": PASSWORD });
    assert_eq!(ask(right(30)).await, is(200, ""));
    assert_eq!(ask(json!({ "days": 31 })).await, is(403, "wrong_password"));
    // The same, a shorter one and going back to the present one need none.
    for days in [json!(30), json!(7), json!(30), json!(null), json!(8)] {
        assert_eq!(ask(json!({ "days": days })).await, is(200, ""), "{days}");
    }

    // One that came into force meanwhile counts, noted or not.
    let pool = test.store().pool();
    asked_earlier(&pool, 31).await;
    assert_eq!(ask(json!({ "days": 30 })).await, is(403, "wrong_password"));

    // With the second factor its code as well.
    let (_, codes) = test.server.turn_on(&test.cookie, PASSWORD).await;
    assert_eq!(ask(right(60)).await, is(401, "code_needed"));
    let mut wrong = right(60);
    wrong["code"] = json!("000000");
    assert_eq!(ask(wrong).await, is(401, "code"));
    let mut with_code = right(60);
    with_code["code"] = json!(codes[0]);
    assert_eq!(ask(with_code).await, is(200, ""));

    // Guessing here is counted as at the sign-in.
    let mut last = is(200, "");
    for _ in 0..20 {
        last = ask(json!({ "days": 365, "password": "a guess" })).await;
        if last.0 == 429 {
            break;
        }
    }
    assert_eq!(last.0, 429, "{last:?}");
    drop(pool);
    test.server.stop().await;
}

#[tokio::test]
async fn the_list_of_what_happened_tells_of_other_notices() {
    let test = Setup::new("lock-notices-changed").await;
    let settings = |days: u32| json!({ "channels": [], "events": [], "overdue_days": days, "language": "en", "password": PASSWORD });
    for days in [5, 5, 6] {
        let saved = test.web("PUT", "/notices", settings(days)).await;
        assert_eq!(saved.status, 204, "{}", saved.text);
    }
    let found = test.web("GET", "/activity", Value::Null).await.body;
    let deeds = found.as_array().unwrap().iter();
    let deeds = deeds.filter(|entry| entry["deed"] == "notices_changed");
    assert_eq!(deeds.count(), 2, "{found}");
    for event in ["notices_changed", "weekly"] {
        let mut wrong = settings(5);
        wrong["events"] = json!([event]);
        assert_eq!(test.web("PUT", "/notices", wrong).await.status, 422);
    }
    test.server.stop().await;
}

/// Many channels in turn, each taken out with the next save: the server neither sends to all of them
/// at once nor drops one that still has to hear of it.
#[tokio::test]
async fn channels_of_before_are_limited_and_sent_to_a_few_at_a_time() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

    let test = Setup::new("lock-many-channels").await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let counts = Arc::new([const { AtomicUsize::new(0) }; 3]);
    let counting = counts.clone();
    tokio::spawn(async move {
        loop {
            let (mut stream, _) = listener.accept().await.unwrap();
            let counts = counting.clone();
            tokio::spawn(async move {
                let [open, most, all] = &*counts;
                most.fetch_max(open.fetch_add(1, Ordering::SeqCst) + 1, Ordering::SeqCst);
                let _ = stream.read(&mut [0; 4096]).await;
                tokio::time::sleep(Duration::from_millis(200)).await;
                open.fetch_sub(1, Ordering::SeqCst);
                all.fetch_add(1, Ordering::SeqCst);
                let answer = b"HTTP/1.1 200 OK\r\ncontent-length: 0\r\nconnection: close\r\n\r\n";
                let _ = stream.write_all(answer).await;
            });
        }
    });
    let save = async |channels: Vec<usize>| {
        let hook = |id| json!({ "type": "webhook", "url": format!("http://{address}/{id}") });
        let channels: Vec<Value> = channels.into_iter().map(hook).collect();
        let settings = json!({
            "channels": channels, "events": ["lock_lowering"], "overdue_days": 5, "language": "en",
            "password": PASSWORD
        });
        test.web("PUT", "/notices", settings).await
    };
    for id in 0..=20 {
        assert_eq!(save(vec![id]).await.status, 204, "{id}");
    }
    let refused = save(vec![21]).await;
    assert_eq!((refused.status, refused.code()), (429, "notices_waiting"));
    assert_eq!(save(vec![]).await.status, 429);
    // Nothing of what was refused holds, and one more beside it takes no channel out.
    assert_eq!(save(vec![20, 22]).await.status, 204);

    let app = test.server.app.clone();
    app.notices.deliver(&app.outgoing, now_ms()).await.unwrap();
    let [_, most, all] = &*counts;
    let counted = (most.load(Ordering::SeqCst), all.load(Ordering::SeqCst));
    assert_eq!(counted, (8, 20), "at once, and all of them");
    assert_eq!(save(vec![21]).await.status, 204, "there is room again");
    drop(app);
    test.server.stop().await;
}
