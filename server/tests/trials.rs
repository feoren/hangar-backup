//! Trials of a restore: what is picked, when it is ordered, and what counts as a failure.

use std::sync::Arc;
use std::time::Duration;

use hangar_backup_protocol::agent::{Action, CommandResult};
use hangar_backup_protocol::ease::TrialSettings;
use hangar_backup_protocol::proof::{FileProof, ProofRequest, ProofState, Prover, ReadTicket};
use hangar_backup_protocol::{reason, BackupKind, ChunkId, ChunkRef, Entry, EntryKind, RunState};
use hangar_backup_server::app::App;
use hangar_backup_server::jobs::JobsError;
use hangar_backup_server::notices::Disk;
use hangar_backup_server::person::Person;
use hangar_backup_server::restores::RestoreError;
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
    sqlx::query("UPDATE devices SET features = 'trial_proof' WHERE id = ?")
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

/// The content of a file as its device has it.
async fn content(app: &App, snapshot: i64, path: &str) -> Vec<u8> {
    let entry = app.store.entry(Person::Admin, snapshot, path);
    let EntryKind::File { chunks, .. } = entry.await.unwrap().kind else {
        panic!("{path} is no file");
    };
    let mut content = Vec::new();
    for chunk in chunks {
        content.extend(app.store.chunk(chunk.id).await.unwrap());
    }
    content
}

fn proof(asked: &ProofRequest, path: &str, content: &[u8]) -> FileProof {
    let mut prover = Prover::new(&asked.nonce, path, content.len() as u64);
    prover.update(content);
    FileProof {
        path: path.to_owned(),
        proof: prover.finish(),
    }
}

/// Shows the files of the trial as a device does that still has all of them. Returns those it got.
async fn show(app: &App, job: NewRun, id: i64, snapshot: i64) -> Vec<String> {
    shown(app, job, id, snapshot).await.0
}

/// The same with what they are read with.
async fn shown(app: &App, job: NewRun, id: i64, snapshot: i64) -> (Vec<String>, Vec<ReadTicket>) {
    let asked = app.commands.proof_request(&app.store, job.device, id);
    let asked = asked.await.unwrap();
    let (mut proven, mut tickets) = (Vec::new(), Vec::new());
    for file in &asked.files {
        let content = content(app, snapshot, &file.path).await;
        assert_eq!(content.len() as u64, file.size);
        let given = proof(&asked, &file.path, &content);
        let answer = app.commands.check_proof(&app.store, job.device, id, &given);
        let answer = answer.await.unwrap();
        assert_eq!(answer.state, ProofState::Proven);
        proven.push(file.path.clone());
        tickets.push(answer.ticket.unwrap());
        if answer.enough {
            break;
        }
    }
    (proven, tickets)
}

/// The device answers, for a result with files after it has shown that it has them.
async fn answer(app: &App, job: NewRun, result: CommandResult, now: i64) {
    let (id, snapshot, _) = asked(app, job).await.expect("a trial");
    if matches!(result, CommandResult::Restored { .. }) {
        show(app, job, id, snapshot).await;
    }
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
async fn a_silent_device_is_noted_and_not_asked_all_day() {
    let folders = Folders::new("trial-silent");
    let app = app(&folders).await;
    let now = now_ms();
    let job = able(&app, 1, now).await;
    back_up(&app.store, job, &[b"one"]).await;
    assert!(next(&app, now).await);
    app.commands.tidy(now + DAY + 1).await.unwrap();
    assert!(asked(&app, job).await.is_none(), "withdrawn");
    let noted = async || {
        let told = app.commands.trials().await.unwrap().jobs;
        let times: Vec<i64> = sqlx::query_scalar("SELECT untried_times FROM trials")
            .fetch_all(&app.store.pool())
            .await
            .unwrap();
        assert_eq!((told.len(), told[0].files, told[0].failed), (1, 0, 0));
        let code = told[0].reason.as_ref().map(|reason| reason.code.clone());
        (code, times[0], told[0].finished_at)
    };
    let silent = (Some(reason::TRIAL_UNANSWERED.to_owned()), 1, now / 1000);
    assert_eq!(noted().await, silent, "nothing is wrong with the backup");
    assert!(next(&app, now + DAY + 2).await);

    // The admin does not want it now.
    let (id, ..) = asked(&app, job).await.unwrap();
    app.commands.cancel(id, now + DAY + 3).await.unwrap();
    assert!(!next(&app, now + DAY + 2 * HOUR).await);
    assert_eq!(noted().await, silent, "withdrawn is not silent");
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
    // What was told begins anew.
    for time in 0..2 {
        now += 8 * DAY;
        assert!(next(&app, now).await, "{time}");
        answer(&app, job, no_room(), now).await;
        assert!(look(now).await.is_empty());
    }
    // A good one in between hides none that was not told yet.
    now += 2 * DAY;
    assert!(next(&app, now).await);
    answer(&app, job, restored(1, 0), now).await;
    assert!(look(now).await.is_empty());
    now += 8 * DAY;
    assert!(next(&app, now).await);
    answer(&app, job, no_room(), now).await;
    assert_eq!(look(now).await.len(), 1);
    // Long ago is over.
    now += 2 * DAY;
    assert!(next(&app, now).await);
    answer(&app, job, restored(1, 0), now).await;
    look(now).await;
    for _ in 0..4 {
        now += 40 * DAY;
        assert!(next(&app, now).await);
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
    let told = commands.trials().await.unwrap().jobs;
    assert_eq!((told.len(), told[0].files, told[0].failed), (1, 0, 0));
    assert!(told[0].message.is_some(), "it did not pass");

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
        .agent("GET", &poll("trial_proof"), token, Value::Null)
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
        .agent("GET", &poll("trial_proof"), token, Value::Null)
        .await;
    let command = &polled.body["commands"][0];
    assert_eq!(command["action"], "try_restore");
    assert_eq!(command["snapshot_id"], snapshot);
    assert_eq!(command["platform"], "linux");
    let paths = command["paths"].as_array().unwrap();
    assert_eq!(paths.len(), 9, "some to spare");

    // The key of the device alone opens nothing.
    let list = format!("/commands/{id}/entries?page=0");
    let closed = server.agent("GET", &list, token, Value::Null).await;
    assert_eq!((closed.status, closed.code()), (409, "over"));
    for content in &contents {
        let chunk = ChunkId::of(content);
        let path = format!("/commands/{id}/chunks/{chunk}?page=0");
        let answer = server.agent("GET", &path, token, Value::Null).await;
        assert_eq!((answer.status, answer.code()), (409, "over"));
    }

    let route = format!("/commands/{id}/proof");
    let asked = server.agent("GET", &route, token, Value::Null).await;
    let again = server.agent("GET", &route, token, Value::Null).await;
    assert_eq!(asked.body, again.body, "one number for one order");
    let asked: ProofRequest = serde_json::from_value(asked.body).unwrap();
    let stranger = json!({ "path": "/etc/shadow", "proof": "00".repeat(32) });
    let refused = server.agent("POST", &route, token, stranger).await;
    assert_eq!((refused.status, refused.code()), (403, "not_included"));
    let (mut proven, mut tickets) = (Vec::new(), Vec::new());
    for (number, file) in asked.files.iter().enumerate() {
        let content = content(&server.app, snapshot, &file.path).await;
        // The first has changed since.
        let content = if number == 0 { vec![0; 100] } else { content };
        let given = proof(&asked, &file.path, &content);
        let given = serde_json::to_value(given).unwrap();
        let mut answer = server.agent("POST", &route, token, given).await.body;
        let ticket = answer.as_object_mut().unwrap().remove("ticket");
        let state =
            ["refused", "proven", "refused"][usize::from(number > 0) + usize::from(number > 5)];
        assert_eq!(answer, json!({ "state": state, "enough": number >= 5 }));
        assert_eq!(ticket.is_some(), state == "proven");
        if let Some(ticket) = ticket {
            proven.push(json!(file.path));
            tickets.push(ticket.as_str().unwrap().to_owned());
        }
    }

    // The key of the device alone is not enough.
    let page = server.agent("GET", &list, token, Value::Null).await;
    assert_eq!((page.status, page.code()), (409, "over"));
    let read = async |path: &str| {
        let headers = format!(
            "hangar-backup-protocol: 1\r\nAuthorization: Bearer {token}\r\n\
             hangar-backup-read-tickets: {}\r\n",
            tickets.join(",")
        );
        let path = format!("/agent/v1{path}");
        server.raw("GET", &path, &headers, "").await
    };
    let page = read(&list).await;
    let mut readable = 0;
    for entry in page.body["entries"].as_array().unwrap() {
        if entry["kind"]["type"] == "file" {
            assert!(proven.contains(&entry["path"]));
            let chunk = entry["kind"]["chunks"][0]["id"].as_str().unwrap();
            let path = format!("/commands/{id}/chunks/{chunk}?page=0");
            let closed = server.agent("GET", &path, token, Value::Null).await;
            assert_eq!(closed.status, 409);
            let chunk = read(&path).await;
            assert_eq!((chunk.status, chunk.bytes.len()), (200, 100));
            readable += 1;
        }
    }
    assert_eq!(readable, 5);
    for content in &contents {
        let chunk = hangar_backup_protocol::ChunkId::of(content);
        let path = format!("/commands/{id}/chunks/{chunk}?page=0");
        let answer = read(&path).await;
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

/// Whoever stole the key of a device, and nothing else, starts a run, asks for the list of the last
/// backup and lists a file made of the chunks of others.
async fn decoy(app: &App, job: NewRun, victim: i64) -> Vec<ChunkRef> {
    let kind = BackupKind::Incremental;
    let run = start(&app.store, NewRun { kind, ..job }).await;
    let (names, _) = app.store.earlier_files(run, victim, 0).await.unwrap();
    let chunks = names.iter().flat_map(|entry| match &entry.kind {
        EntryKind::File { chunks, .. } => chunks.clone(),
        _ => Vec::new(),
    });
    let chunks: Vec<ChunkRef> = chunks.filter(|chunk| chunk.len == 300_000).collect();
    let size = chunks.iter().map(|chunk| u64::from(chunk.len)).sum();
    let mut loot = file("/home/me/loot", &[]);
    loot.kind = EntryKind::File {
        size,
        chunks: chunks.clone(),
    };
    let list = [home(), vec![loot]].concat();
    app.store.put_page(run, 0, list).await.unwrap();
    let end = end(RunState::Succeeded, 1);
    app.store.finish_run(run, end).await.unwrap();
    chunks
}

#[tokio::test]
async fn the_key_of_a_device_alone_gets_nothing_in_plain() {
    let folders = Folders::new("trial-thief");
    let web = Web::start().await;
    let app = app(&folders).await;
    let settings = json!({
        "channels": [{ "type": "webhook", "url": web.url("/hook") }],
        "events": ["trial_failed"], "overdue_days": 5, "language": "en"
    });
    let settings = serde_json::from_value(settings).unwrap();
    app.notices.save(settings).await.unwrap();
    let mut now = now_ms();
    let job = able(&app, 1, now).await;
    let secrets: Vec<Vec<u8>> = (1..=8).map(|byte| vec![byte; 300_000]).collect();
    let secrets: Vec<&[u8]> = secrets.iter().map(Vec::as_slice).collect();
    let victim = back_up(&app.store, job, &secrets).await;
    let chunks = decoy(&app, job, victim).await;
    assert_eq!(chunks.len(), 8);

    let mut told = Vec::new();
    for day in 1..=3 {
        assert!(next(&app, now).await, "{day}");
        let (id, _, paths) = asked(&app, job).await.unwrap();
        assert_eq!(paths, ["/home/me/loot"]);
        let commands = &app.commands;
        let closed = async || {
            let list = app
                .restores
                .entries(&app.store, commands, job.device, id, 0, &[]);
            assert!(matches!(
                list.await,
                Err(RestoreError::Order(JobsError::Over))
            ));
            for chunk in &chunks {
                let got =
                    app.restores
                        .chunk(&app.store, commands, job.device, id, 0, chunk.id, &[]);
                assert!(got.await.is_err());
            }
        };
        closed().await;
        // All that is known are the ids, and what they are of has to be shown.
        let ids: Vec<u8> = chunks
            .iter()
            .flat_map(|chunk| *chunk.id.as_bytes())
            .collect();
        let request = commands.proof_request(&app.store, job.device, id);
        let request = request.await.unwrap();
        let given = proof(&request, "/home/me/loot", &ids);
        let answer = commands.check_proof(&app.store, job.device, id, &given);
        assert_eq!(answer.await.unwrap().state, ProofState::Refused);
        closed().await;
        // One answer for each file: nobody goes on guessing.
        let right = proof(&request, "/home/me/loot", &secrets.concat());
        let answer = commands.check_proof(&app.store, job.device, id, &right);
        assert_eq!(answer.await.unwrap().state, ProofState::Refused);
        closed().await;

        let answered = commands.answer(job.device, id, restored(1, 0), now);
        answered.await.unwrap();
        let kept = &commands.trials().await.unwrap().jobs[0];
        assert_eq!((kept.files, kept.failed), (0, 0), "that was no trial");
        let code = kept.reason.as_ref().map(|reason| reason.code.as_str());
        assert_eq!(code, Some(reason::TRIAL_UNPROVEN));
        let disk = Some(Disk {
            free: 1 << 40,
            total: 1 << 41,
        });
        app.notices.look(disk, now).await.unwrap();
        app.notices.deliver(&app.outgoing, now).await.unwrap();
        told.push(web.take().len());
        now += DAY + 1;
    }
    assert_eq!(told, [0, 0, 1], "the admin hears of it");
    close(app).await;
}

/// Whoever stole the key picks the file, the device itself shows it, and the thief asks at that
/// moment.
#[tokio::test]
async fn a_thief_does_not_read_what_the_device_has_shown() {
    let folders = Folders::new("trial-parallel-thief");
    let app = app(&folders).await;
    let now = now_ms();
    let job = able(&app, 1, now).await;
    let wanted = vec![9_u8; 300_000];
    let victim = back_up(&app.store, job, &[&[1; 300_000], &wanted]).await;
    let kind = BackupKind::Incremental;
    let run = start(&app.store, NewRun { kind, ..job }).await;
    let (entries, _) = app.store.earlier_files(run, victim, 0).await.unwrap();
    let chosen = |entry: &Entry| entry.path.ends_with("00001.txt");
    let chosen = entries.into_iter().find(chosen).unwrap();
    let path = chosen.path.clone();
    let list = [home(), vec![chosen]].concat();
    app.store.put_page(run, 0, list).await.unwrap();
    let ended = app.store.finish_run(run, end(RunState::Succeeded, 1));
    ended.await.unwrap();

    assert!(next(&app, now).await);
    let (id, snapshot, paths) = asked(&app, job).await.unwrap();
    assert_eq!((snapshot, &paths), (run.run, &vec![path.clone()]));
    let (_, tickets) = shown(&app, job, id, snapshot).await;

    let (store, commands, device) = (&app.store, &app.commands, job.device);
    let chunk = ChunkId::of(&wanted);
    for guessed in [vec![], vec![ReadTicket::from_bytes([0; 32]); 5]] {
        let list = app
            .restores
            .entries(store, commands, device, id, 0, &guessed);
        let list = list.await;
        assert!(matches!(list, Err(RestoreError::Order(JobsError::Over))));
        let got = app
            .restores
            .chunk(store, commands, device, id, 0, chunk, &guessed);
        let got = got.await;
        assert!(matches!(got, Err(RestoreError::Order(JobsError::Over))));
    }
    // Asking for the ticket again takes the same proof again.
    let request = commands.proof_request(store, device, id).await.unwrap();
    let wrong = proof(&request, &path, chunk.as_bytes());
    let answer = commands
        .check_proof(store, device, id, &wrong)
        .await
        .unwrap();
    assert_eq!((answer.state, answer.ticket), (ProofState::Refused, None));
    let right = proof(&request, &path, &wanted);
    let answer = commands
        .check_proof(store, device, id, &right)
        .await
        .unwrap();
    assert_eq!(answer.state, ProofState::Proven);
    assert_eq!(answer.ticket.as_ref(), tickets.first());

    // The device itself reads on.
    let list = app
        .restores
        .entries(store, commands, device, id, 0, &tickets);
    assert_eq!(list.await.unwrap().entries.len(), 1);
    let got = app
        .restores
        .chunk(store, commands, device, id, 0, chunk, &tickets);
    assert!(got.await.unwrap() == wanted);
    close(app).await;
}

/// One proof opens one file.
#[tokio::test]
async fn a_ticket_reads_only_its_own_file() {
    let folders = Folders::new("trial-tickets");
    let app = app(&folders).await;
    let now = now_ms();
    let job = able(&app, 1, now).await;
    let contents = [vec![1_u8; 300_000], vec![2_u8; 300_000]];
    let refs: Vec<&[u8]> = contents.iter().map(Vec::as_slice).collect();
    back_up(&app.store, job, &refs).await;
    assert!(next(&app, now).await);
    let (id, snapshot, _) = asked(&app, job).await.unwrap();
    let (paths, tickets) = shown(&app, job, id, snapshot).await;
    assert_eq!(paths.len(), 2);
    assert!(tickets[0] != tickets[1]);
    let (store, commands, device) = (&app.store, &app.commands, job.device);
    for (path, ticket) in paths.iter().zip(&tickets) {
        let one = [*ticket];
        let list = app.restores.entries(store, commands, device, id, 0, &one);
        let list = list.await.unwrap().entries;
        assert_eq!(list.len(), 1);
        assert_eq!(&list[0].path, path);
        for (at, content) in contents.iter().enumerate() {
            let chunk = ChunkId::of(content);
            let got = app
                .restores
                .chunk(store, commands, device, id, 0, chunk, &one);
            assert_eq!(got.await.is_ok(), path.ends_with(&format!("{at}.txt")));
        }
    }
    let list = app
        .restores
        .entries(store, commands, device, id, 0, &tickets);
    assert_eq!(list.await.unwrap().entries.len(), 2);
    close(app).await;
}

/// The key of the device allows two connections. Whoever goes back and forth between two files gets
/// neither read more than once, and who ends the reading is not who began it.
#[tokio::test]
async fn going_back_and_forth_reads_no_file_twice() {
    let folders = Folders::new("trial-back-and-forth");
    let mut app = Arc::into_inner(app(&folders).await).unwrap();
    app.commands.set_read_at_once(Duration::ZERO);
    let now = now_ms();
    let job = able(&app, 1, now).await;
    let run = start(&app.store, job).await;
    let pieces: Vec<Vec<u8>> = (1..=6).map(|byte| vec![byte; 300_000]).collect();
    for piece in &pieces {
        put(&app.store, run, piece).await.unwrap();
    }
    let parts = &pieces;
    let of =
        |at: std::ops::Range<usize>| -> Vec<&[u8]> { at.map(|at| parts[at].as_slice()).collect() };
    let files = vec![file("/home/me/a", &of(0..3)), file("/home/me/b", &of(3..6))];
    let list = [home(), files].concat();
    app.store.put_page(run, 0, list).await.unwrap();
    let ended = app.store.finish_run(run, end(RunState::Succeeded, 1));
    ended.await.unwrap();
    assert!(next(&app, now).await);
    let (id, _, _) = asked(&app, job).await.unwrap();
    let (store, commands, device) = (&app.store, &app.commands, job.device);
    let request = commands.proof_request(store, device, id).await.unwrap();
    let a = proof(&request, "/home/me/a", &pieces[..3].concat());
    let b = proof(&request, "/home/me/b", &pieces[3..].concat());
    let wrong = proof(&request, "/home/me/b", b"wrong");
    let mut answers = Vec::new();
    for given in [&a, &b, &a, &b, &a, &wrong, &b] {
        let answer = commands.check_proof(store, device, id, given);
        let answer = answer.await.unwrap();
        answers.push((answer.state, answer.ticket.is_some()));
    }
    let checking = (ProofState::Checking, false);
    let proven = (ProofState::Proven, true);
    // The one with the wrong proof made the server read the last part, and hears nothing of it.
    let refused = (ProofState::Refused, false);
    assert_eq!(
        answers,
        [checking, checking, checking, checking, proven, refused, proven]
    );
}

#[tokio::test]
async fn an_agent_that_shows_nothing_is_not_asked() {
    let folders = Folders::new("trial-old-agent");
    let app = app(&folders).await;
    let now = now_ms();
    let job = able(&app, 1, now).await;
    back_up(&app.store, job, &[b"one"]).await;
    sqlx::query("UPDATE devices SET features = 'keep_both,trial,no_links'")
        .execute(&app.store.pool())
        .await
        .unwrap();
    assert!(!next(&app, now).await);
    let ordered = app.commands.order_trial(&app.store, job.job, now).await;
    assert!(matches!(
        ordered,
        Err(RestoreError::Order(JobsError::Unsupported))
    ));
    close(app).await;
}

/// The server notices it while it compares, whatever the device has.
#[tokio::test]
async fn a_backup_that_is_damaged_fails_the_trial() {
    let folders = Folders::new("trial-broken-chunk");
    let app = app(&folders).await;
    let now = now_ms();
    let job = able(&app, 1, now).await;
    let contents: Vec<Vec<u8>> = (1..=2).map(|byte| vec![byte; 300_000]).collect();
    let refs: Vec<&[u8]> = contents.iter().map(Vec::as_slice).collect();
    let snapshot = back_up(&app.store, job, &refs[..1]).await;
    let intact = folders.files("chunks");
    let both = back_up(&app.store, job, &refs).await;
    assert_ne!(snapshot, both);
    for chunk in folders.files("chunks") {
        if !intact.contains(&chunk) {
            std::fs::write(chunk, [1; 60]).unwrap();
        }
    }
    assert!(next(&app, now).await);
    let (id, _, paths) = asked(&app, job).await.unwrap();
    assert_eq!(paths.len(), 2);
    let request = app.commands.proof_request(&app.store, job.device, id);
    let request = request.await.unwrap();
    let mut states = Vec::new();
    for (path, content) in ["/home/me/00000.txt", "/home/me/00001.txt"]
        .iter()
        .zip(&contents)
    {
        let given = proof(&request, path, content);
        let answer = app.commands.check_proof(&app.store, job.device, id, &given);
        states.push(answer.await.unwrap().state);
    }
    assert_eq!(states, [ProofState::Proven, ProofState::Refused]);
    let answered = app.commands.answer(job.device, id, restored(1, 0), now);
    answered.await.unwrap();
    let kept = &app.commands.trials().await.unwrap().jobs[0];
    assert_eq!(kept.failed, 1);
    let code = kept.reason.as_ref().map(|reason| reason.code.as_str());
    assert_eq!(code, Some(reason::BACKUP_DAMAGED));
    close(app).await;
}

/// Also when it is the smallest one, and the only one.
#[tokio::test]
async fn a_file_beyond_the_hard_limit_is_not_drawn() {
    let folders = Folders::new("trial-giant");
    let app = app(&folders).await;
    let job = add_job(&app.store, 1).await;
    let run = start(&app.store, job).await;
    let piece = vec![7; 4 * 1024 * 1024];
    put(&app.store, run, &piece).await.unwrap();
    let of = |pieces: usize| {
        let mut giant = file("/home/me/giant", &[]);
        let chunk = ChunkRef {
            id: ChunkId::of(&piece),
            len: 4 * 1024 * 1024,
        };
        giant.kind = EntryKind::File {
            size: (pieces * piece.len()) as u64,
            chunks: vec![chunk; pieces],
        };
        [home(), vec![giant]].concat()
    };
    app.store.put_page(run, 0, of(257)).await.unwrap();
    let end_of = |pages| end(RunState::Succeeded, pages);
    app.store.finish_run(run, end_of(1)).await.unwrap();
    let picked = app.store.sample(run.run, 5, 1000).await;
    assert!(
        matches!(picked, Err(StoreError::NothingToTry)),
        "{picked:?}"
    );
    let run = start(&app.store, job).await;
    put(&app.store, run, &piece).await.unwrap();
    app.store.put_page(run, 0, of(256)).await.unwrap();
    app.store.finish_run(run, end_of(1)).await.unwrap();
    let picked = app.store.sample(run.run, 5, 1000).await.unwrap();
    assert_eq!(picked, ["/home/me/giant"], "1 GiB still is");
    close(app).await;
}

/// A drive that is not there now shows nothing, and that would look like a trouble.
#[tokio::test]
async fn a_job_of_a_drive_is_tried_soon_after_its_backup() {
    let folders = Folders::new("trial-drive");
    let app = app(&folders).await;
    let now = now_ms();
    let job = able(&app, 1, now).await;
    back_up(&app.store, job, &[b"one"]).await;
    sqlx::query(
        "UPDATE jobs SET settings = json_set(settings, '$.on_connect',
           json('{\"volume\":\"v\",\"every_hours\":24}'))",
    )
    .execute(&app.store.pool())
    .await
    .unwrap();
    assert!(!next(&app, now + 5 * HOUR).await);
    assert!(next(&app, now + HOUR).await);
    close(app).await;
}
