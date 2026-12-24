//! Kept backups, the alarm for mass changes, and the states of a file over the backups.

use hangar_backup_protocol::watch::{RefusedDelete, RefusedReason};
use hangar_backup_protocol::{Entry, RunState};
use hangar_backup_server::app::App;
use hangar_backup_server::person::Person;
use hangar_backup_server::store::{Difference, NewRun, Store, StoreError};

mod common;
use common::backups::*;

/// A backup with these files, `per_page` entries on each page.
async fn back_up_named(
    store: &Store,
    job: NewRun,
    files: &[(String, &[u8])],
    per_page: usize,
) -> i64 {
    let run = start(store, job).await;
    let mut entries = home();
    for (name, content) in files {
        put(store, run, content).await.unwrap();
        entries.push(file(&format!("/home/me/{name}"), &[content]));
    }
    let mut pages = 0;
    for page in entries.chunks(per_page) {
        let page: Vec<Entry> = page.to_vec();
        store.put_page(run, pages, page).await.unwrap();
        pages += 1;
    }
    let succeeded = end(RunState::Succeeded, pages);
    store.finish_run(run, succeeded).await.unwrap();
    run.run
}

fn names(range: std::ops::Range<u32>, content: &[u8]) -> Vec<(String, &[u8])> {
    range.map(|n| (format!("{n:05}"), content)).collect()
}

async fn alarms(app: &App) -> Vec<(i64, u64, u64, u64, Option<i64>)> {
    let alarms = app.store.alarms().await.unwrap();
    let figures = alarms
        .iter()
        .map(|a| (a.id, a.changed, a.removed, a.total, a.before));
    figures.collect()
}

#[tokio::test]
async fn a_kept_backup_outlives_its_rule_and_the_database() {
    let folders = Folders::new("kept");
    let app_one = app(&folders).await;
    let job = add_job(&app_one.store, 1).await;
    let mut ids = Vec::new();
    for content in [b"1", b"2", b"3", b"4"] {
        ids.push(back_up(&app_one.store, job, &[content]).await);
    }
    let store = &app_one.store;
    for label in ["", "  ", "a\nb", &"x".repeat(101)] {
        let refused = store.keep_snapshot(ids[0], label).await;
        assert!(matches!(refused, Err(StoreError::KeepLabel)), "{label:?}");
    }
    store
        .keep_snapshot(ids[0], " before the update ")
        .await
        .unwrap();
    let kept = app_one.jobs.run(ids[0]).await.unwrap().kept;
    assert_eq!(kept.as_deref(), Some("before the update"));
    let refused = store.delete_snapshot(ids[0]).await;
    assert!(matches!(refused, Err(StoreError::Kept(id)) if id == ids[0]));

    keep_last(&app_one, job.job, 1).await;
    age(&app_one, job.job, 30).await;
    app_one.clean().await;
    assert_eq!(left(&app_one).await, [ids[0], ids[3]]);
    let App { store, .. } = std::sync::Arc::into_inner(app_one).unwrap();
    store.close().await;

    std::fs::remove_file(folders.data().join(DATABASE)).unwrap();
    let rebuilt = Store::rebuild(&folders.data(), &folders.config()).await;
    assert_eq!(rebuilt.unwrap().snapshots, 2);
    let app_two = app(&folders).await;
    let kept = app_two.jobs.run(ids[0]).await.unwrap().kept;
    assert_eq!(kept.as_deref(), Some("before the update"));
    app_two.store.resume_retention().await.unwrap();
    // The manifests are from before the rule.
    keep_last(&app_two, job.job, 1).await;
    age(&app_two, job.job, 30).await;
    app_two.clean().await;
    assert_eq!(left(&app_two).await, [ids[0], ids[3]]);
    assert_eq!(read_back(&app_two.store, ids[0]).await, [b"1"]);

    app_two.store.release_snapshot(ids[0]).await.unwrap();
    app_two.clean().await;
    assert_eq!(left(&app_two).await, [ids[3]]);
}

/// The server ended between the manifest and the database, or the database is an older copy.
#[tokio::test]
async fn a_mark_only_the_manifest_knows_counts() {
    let folders = Folders::new("kept-manifest");
    let app = app(&folders).await;
    let job = add_job(&app.store, 1).await;
    let first = back_up(&app.store, job, &[b"1"]).await;
    let last = back_up(&app.store, job, &[b"2"]).await;
    app.store.keep_snapshot(first, "tax").await.unwrap();
    sqlx::query("UPDATE runs SET kept = NULL")
        .execute(&app.store.pool())
        .await
        .unwrap();
    keep_last(&app, job.job, 1).await;
    age(&app, job.job, 30).await;
    app.clean().await;
    assert_eq!(left(&app).await, [first, last]);
    let kept = app.jobs.run(first).await.unwrap().kept;
    assert_eq!(kept.as_deref(), Some("tax"));
}

#[tokio::test]
async fn several_backups_go_at_once_and_one_that_cannot_keeps_no_other() {
    let folders = Folders::new("delete-several");
    let store = folders.open().await.unwrap();
    let job = add_job(&store, 1).await;
    let mut ids = Vec::new();
    for content in [b"1", b"2", b"3", b"4"] {
        ids.push(back_up(&store, job, &[content]).await);
    }
    store.keep_snapshot(ids[1], "tax").await.unwrap();
    sqlx::query(
        "INSERT INTO commands (device_id, action, snapshot_id, created_ms) VALUES (?, x'', ?, 0)",
    )
    .bind(job.device)
    .bind(ids[2])
    .execute(&store.pool())
    .await
    .unwrap();
    let asked = [ids[0], ids[1], ids[2], ids[0], 999];
    let answer = store.delete_snapshots(&asked).await.unwrap();
    assert_eq!(
        answer.deleted,
        [ids[0], 999],
        "gone already counts as deleted"
    );
    let refused = |id, reason| RefusedDelete { id, reason };
    let expected = [
        refused(ids[1], RefusedReason::Kept),
        refused(ids[2], RefusedReason::Restoring),
    ];
    assert_eq!(answer.refused, expected);
    let too_many = store.delete_snapshots(&[1; 1001]).await;
    assert!(matches!(too_many, Err(StoreError::TooManyIds)));
    store.sweep().await.unwrap();
    assert!(!folders.data().join("manifests/1.manifest").exists());
    assert_eq!(read_back(&store, ids[3]).await, [b"4"]);
}

#[tokio::test]
async fn two_lists_are_compared_page_by_page() {
    let folders = Folders::new("compare");
    let store = folders.open().await.unwrap();
    let job = add_job(&store, 1).await;
    let mut files = names(0..40, b"old");
    let before = back_up_named(&store, job, &files, 5).await;
    files[20].1 = b"new";
    files.remove(30);
    files.push(("00099".into(), b"more"));
    let after = back_up_named(&store, job, &files, 5).await;
    let mut seen = Vec::new();
    let total = store
        .compare(before, after, |difference| {
            seen.push(match difference {
                Difference::Added(entry) => format!("+{}", entry.path),
                Difference::Changed { after, .. } => format!("~{}", after.path),
                Difference::Removed(entry) => format!("-{}", entry.path),
            });
        })
        .await
        .unwrap();
    assert_eq!(total, 40);
    let expected = ["~/home/me/00020", "-/home/me/00030", "+/home/me/00099"];
    assert_eq!(seen, expected);
}

#[tokio::test]
async fn a_mass_change_raises_one_alarm_and_holds_back_retention() {
    let folders = Folders::new("alarm");
    let app = app(&folders).await;
    let job = add_job(&app.store, 1).await;
    keep_last(&app, job.job, 1).await;
    let good = back_up_named(&app.store, job, &names(0..200, b"good"), 64).await;
    app.clean().await;
    assert!(alarms(&app).await.is_empty(), "nothing to compare with");

    // A few changes are everyday life.
    let mut files = names(0..200, b"good");
    for file in &mut files[..79] {
        file.1 = b"edited";
    }
    let edited = back_up_named(&app.store, job, &files, 64).await;
    age(&app, job.job, 30).await;
    app.clean().await;
    assert!(alarms(&app).await.is_empty());
    assert_eq!(left(&app).await, [edited]);

    // Everything encrypted, half of it under another name.
    let mut files = names(0..100, b"locked");
    files.extend((100..200).map(|n| (format!("{n:05}.locked"), b"locked".as_slice())));
    let locked = back_up_named(&app.store, job, &files, 64).await;
    assert!(locked > good);
    // Not looked at yet: retention waits all the same.
    age(&app, job.job, 30).await;
    app.store.retain(i64::MAX / 2).await.unwrap();
    assert_eq!(left(&app).await, [edited, locked]);
    app.clean().await;
    assert_eq!(alarms(&app).await, [(locked, 100, 100, 200, Some(edited))]);
    assert_eq!(left(&app).await, [edited, locked]);

    // The next one changes nothing more, and the alarm stays.
    let again = back_up_named(&app.store, job, &files, 64).await;
    age(&app, job.job, 30).await;
    app.clean().await;
    assert_eq!(alarms(&app).await.len(), 1);
    assert_eq!(left(&app).await, [edited, locked, again]);

    app.store.dismiss_alarm(locked).await.unwrap();
    app.store.dismiss_alarm(locked).await.unwrap();
    assert!(app.store.dismiss_alarm(again).await.is_err());
    assert!(alarms(&app).await.is_empty());
    app.clean().await;
    assert_eq!(left(&app).await, [again]);
}

/// A backup of a thousand files, of which so many are encrypted.
async fn encrypted(app: &App, job: NewRun, count: usize, mark: &[u8]) -> i64 {
    let mut files = names(0..1000, b"good");
    for file in &mut files[..count] {
        file.1 = b"locked";
    }
    files.push(("mark".into(), mark));
    back_up_named(&app.store, job, &files, 256).await
}

/// Each step alone stays below the threshold.
#[tokio::test]
async fn files_encrypted_in_steps_raise_the_alarm_too() {
    let folders = Folders::new("alarm-steps");
    let app = app(&folders).await;
    let job = add_job(&app.store, 1).await;
    keep_last(&app, job.job, 1).await;
    let good = encrypted(&app, job, 0, b"0").await;
    app.clean().await;
    encrypted(&app, job, 390, b"1").await;
    app.clean().await;
    assert!(alarms(&app).await.is_empty());
    let third = encrypted(&app, job, 780, b"2").await;
    app.clean().await;
    // The mark changed as well.
    let raised = (third, 781, 0, 1001, Some(good));
    assert_eq!(alarms(&app).await, [raised]);
    encrypted(&app, job, 1000, b"3").await;
    age(&app, job.job, 30).await;
    app.clean().await;
    assert_eq!(alarms(&app).await, [raised], "told once");
    assert_eq!(left(&app).await.len(), 4, "nothing goes with an open alarm");
    assert_eq!(read_back(&app.store, good).await[0], b"good");

    // What the admin has seen is the measure from then on.
    app.store.dismiss_alarm(third).await.unwrap();
    let last = encrypted(&app, job, 1000, b"4").await;
    app.clean().await;
    assert!(alarms(&app).await.is_empty());
    age(&app, job.job, 30).await;
    app.clean().await;
    assert_eq!(left(&app).await, [last]);
}

/// Retention keeps the measure until a newer backup is old enough to be it.
#[tokio::test]
async fn the_measure_of_the_alarm_is_not_cleaned_up() {
    let folders = Folders::new("alarm-measure");
    let app = app(&folders).await;
    let job = add_job(&app.store, 1).await;
    sqlx::query("UPDATE jobs SET settings = json_set(settings, '$.retention.keep_days', 1)")
        .execute(&app.store.pool())
        .await
        .unwrap();
    let mut ids = Vec::new();
    for day in 0..12_u8 {
        ids.push(encrypted(&app, job, 0, &[day]).await);
        app.clean().await;
        age(&app, job.job, 1).await;
        app.clean().await;
    }
    // The measure, the one that takes its place once it is a week old, and those of the rule.
    let mut left = left(&app).await;
    left.sort_unstable();
    assert_eq!(left, [ids[1], ids[6], ids[10], ids[11]]);
    let locked = encrypted(&app, job, 390, b"x").await;
    app.clean().await;
    assert!(alarms(&app).await.is_empty());
    age(&app, job.job, 1).await;
    let more = encrypted(&app, job, 500, b"y").await;
    app.clean().await;
    assert!(more > locked);
    assert_eq!(alarms(&app).await.len(), 1);
}

/// New files are everyday life, however many there are.
#[tokio::test]
async fn growth_raises_no_alarm() {
    let folders = Folders::new("alarm-growth");
    let app = app(&folders).await;
    let job = add_job(&app.store, 1).await;
    for count in [200, 1000, 3000] {
        back_up_named(&app.store, job, &names(0..count, b"good"), 512).await;
        app.clean().await;
        age(&app, job.job, 3).await;
    }
    assert!(alarms(&app).await.is_empty());
}

/// Whoever takes a folder out of a job knows what they do.
#[tokio::test]
async fn files_the_admin_no_longer_chooses_raise_no_alarm() {
    let folders = Folders::new("alarm-chosen");
    let app = app(&folders).await;
    let job = add_job(&app.store, 1).await;
    back_up_named(&app.store, job, &names(0..200, b"good"), 64).await;
    sqlx::query("UPDATE jobs SET chosen_ms = ?")
        .bind(i64::MAX / 2)
        .execute(&app.store.pool())
        .await
        .unwrap();
    back_up_named(&app.store, job, &names(0..10, b"good"), 64).await;
    app.clean().await;
    assert!(alarms(&app).await.is_empty());
}

#[tokio::test]
async fn a_file_has_each_of_its_states_once() {
    let folders = Folders::new("versions");
    let store = folders.open().await.unwrap();
    let job = add_job(&store, 1).await;
    let mut files = names(0..20, b"same");
    let mut ids = Vec::new();
    for content in [b"one".as_slice(), b"one", b"three", b"one"] {
        files[7].1 = content;
        // Another page changes, so not everything is shared.
        files[19].1 = if ids.len() % 2 == 0 { b"a" } else { b"b" };
        ids.push(back_up_named(&store, job, &files, 5).await);
    }
    files.remove(7);
    back_up_named(&store, job, &files, 5).await;
    let found = store
        .versions(Person::Admin, job.device, "/home/me/00007")
        .await
        .unwrap();
    let states: Vec<_> = found
        .versions
        .iter()
        .map(|one| (one.snapshot_id, one.size))
        .collect();
    assert_eq!(states, [(ids[3], 3), (ids[2], 5), (ids[1], 3)]);
    assert!(!found.more);
    let none = store
        .versions(Person::Admin, job.device, "/home/me/nothing")
        .await;
    assert!(none.unwrap().versions.is_empty());
    let folder = store
        .versions(Person::Admin, job.device, "/home/me")
        .await
        .unwrap();
    assert!(folder.versions.is_empty(), "a folder has no versions");
    assert!(store
        .versions(Person::Admin, 99, "/home/me/00007")
        .await
        .is_err());
    assert!(store
        .versions(Person::Admin, job.device, "/home/../me")
        .await
        .is_err());
}

/// The files of the pages that only the backup `run` names.
async fn own_pages(folders: &Folders, app: &App, run: i64) -> Vec<std::path::PathBuf> {
    let own: Vec<String> = sqlx::query_scalar(
        "SELECT lower(hex(object)) FROM run_pages AS own WHERE run_id = ?1
         AND NOT EXISTS (SELECT 1 FROM run_pages WHERE object = own.object AND run_id != ?1)",
    )
    .bind(run)
    .fetch_all(&app.store.pool())
    .await
    .unwrap();
    let mut files = folders.files("pages");
    files.retain(|file| own.contains(&file.file_name().unwrap().to_str().unwrap().to_owned()));
    assert!(!files.is_empty());
    files
}

async fn waits_to_be_compared(app: &App, run: i64) -> bool {
    sqlx::query_scalar("SELECT to_compare FROM runs WHERE id = ?")
        .bind(run)
        .fetch_one(&app.store.pool())
        .await
        .unwrap()
}

/// A list that is broken, not the new one: the next readable backup takes its place.
#[tokio::test]
async fn a_damaged_list_to_compare_with_hides_no_mass_change() {
    let folders = Folders::new("alarm-damaged-before");
    let app = app(&folders).await;
    let job = add_job(&app.store, 1).await;
    let good = encrypted(&app, job, 0, b"0").await;
    // More than a week later, so that `good` is both the measure and the next older one.
    age(&app, job.job, 8).await;
    let damaged = encrypted(&app, job, 1, b"1").await;
    app.clean().await;
    for file in own_pages(&folders, &app, damaged).await {
        std::fs::remove_file(file).unwrap();
    }
    let locked = encrypted(&app, job, 1000, b"2").await;
    app.clean().await;
    assert_eq!(alarms(&app).await, [(locked, 1001, 0, 1001, Some(good))]);
}

/// The other way round: the older measure is broken, the next one that is not takes its place.
#[tokio::test]
async fn a_damaged_measure_is_replaced_by_the_next_readable_one() {
    let folders = Folders::new("alarm-damaged-measure");
    let app = app(&folders).await;
    let job = add_job(&app.store, 1).await;
    let good = encrypted(&app, job, 0, b"0").await;
    age(&app, job.job, 1).await;
    let measure = encrypted(&app, job, 1, b"1").await;
    age(&app, job.job, 8).await;
    encrypted(&app, job, 350, b"2").await;
    app.clean().await;
    assert!(alarms(&app).await.is_empty());
    for file in own_pages(&folders, &app, measure).await {
        let mut bytes = std::fs::read(&file).unwrap();
        bytes[20] ^= 1;
        std::fs::write(file, bytes).unwrap();
    }
    let third = encrypted(&app, job, 700, b"3").await;
    app.clean().await;
    assert_eq!(alarms(&app).await, [(third, 701, 0, 1001, Some(good))]);
}

/// Only then nothing can be said: the damage of the backup itself is shown elsewhere.
#[tokio::test]
async fn a_damaged_new_list_is_done_without_an_alarm() {
    let folders = Folders::new("alarm-damaged-new");
    let app = app(&folders).await;
    let job = add_job(&app.store, 1).await;
    encrypted(&app, job, 0, b"0").await;
    app.clean().await;
    let locked = encrypted(&app, job, 1000, b"1").await;
    for file in own_pages(&folders, &app, locked).await {
        std::fs::remove_file(file).unwrap();
    }
    app.clean().await;
    assert!(alarms(&app).await.is_empty());
    assert!(!waits_to_be_compared(&app, locked).await);
    let next = encrypted(&app, job, 1000, b"2").await;
    app.clean().await;
    assert_eq!(
        alarms(&app).await[0].0,
        next,
        "the next one is compared with what is readable"
    );
}

/// A disk that does not read for a moment says nothing about the backup.
#[tokio::test]
async fn trouble_reading_puts_the_comparison_off_and_retention_with_it() {
    let folders = Folders::new("alarm-io");
    let app_one = app(&folders).await;
    let job = add_job(&app_one.store, 1).await;
    keep_last(&app_one, job.job, 1).await;
    let good = encrypted(&app_one, job, 0, b"0").await;
    app_one.clean().await;
    let locked = encrypted(&app_one, job, 1000, b"1").await;
    let pages = own_pages(&folders, &app_one, good).await;
    let aside = |file: &std::path::PathBuf| file.with_extension("aside");
    for file in &pages {
        std::fs::rename(file, aside(file)).unwrap();
        // Neither system reads a folder like a file.
        std::fs::create_dir(file).unwrap();
    }
    // Another job is compared all the same.
    let other = add_job(&app_one.store, 2).await;
    back_up_named(&app_one.store, other, &names(0..200, b"good"), 64).await;
    let lost = back_up_named(&app_one.store, other, &names(0..20, b"good"), 64).await;
    age(&app_one, job.job, 30).await;
    app_one.clean().await;
    assert_eq!(alarms(&app_one).await.len(), 1);
    assert_eq!(alarms(&app_one).await[0].0, lost);
    assert!(waits_to_be_compared(&app_one, locked).await);
    assert!(left(&app_one).await.contains(&good), "retention waits");

    for file in &pages {
        std::fs::remove_dir(file).unwrap();
        std::fs::rename(aside(file), file).unwrap();
    }
    app_one.clean().await;
    let waits = waits_to_be_compared(&app_one, locked).await;
    assert!(waits, "not again with every round");
    // A new server does not know of the pause.
    close(app_one).await;
    let app_two = app(&folders).await;
    app_two.clean().await;
    let raised = (locked, 1001, 0, 1001, Some(good));
    assert!(alarms(&app_two).await.contains(&raised));
    assert!(left(&app_two).await.contains(&good));
}
