//! What changed between two backups, told in pieces.

use hangar_backup_protocol::ease::{Change, ChangeKind, MAX_CHANGES};
use hangar_backup_protocol::{Entry, EntryKind, RunState};
use hangar_backup_server::app::App;
use hangar_backup_server::person::Person;
use hangar_backup_server::store::{NewRun, StoreError};
use serde_json::{json, Value};

mod common;
use common::backups::*;
use common::Server;

/// A backup of these pages, whose files hold `old`, `newer` or nothing.
async fn list(app: &App, job: NewRun, pages: Vec<Vec<Entry>>) -> i64 {
    let run = start(&app.store, job).await;
    put(&app.store, run, b"old").await.unwrap();
    put(&app.store, run, b"newer").await.unwrap();
    let count = u32::try_from(pages.len()).unwrap();
    for (number, page) in (0..).zip(pages) {
        app.store.put_page(run, number, page).await.unwrap();
    }
    let end = end(RunState::Succeeded, count);
    app.store.finish_run(run, end).await.unwrap();
    run.run
}

fn below(name: &str, content: &'static [u8]) -> Entry {
    file(&format!("/home/me/{name}"), &[content])
}

fn link(name: &str, target: &str) -> Entry {
    Entry {
        kind: EntryKind::Symlink {
            target: target.into(),
            folder: false,
        },
        ..below(name, b"old")
    }
}

/// Every change, asked for until there is no more, and how many answers that took.
async fn all(app: &App, since: i64, snapshot: i64) -> (Vec<Change>, usize) {
    let (mut changes, mut answers, mut cursor) = (Vec::new(), 0, None);
    loop {
        let page = app
            .store
            .changes(Person::Admin, since, snapshot, cursor.as_deref())
            .await;
        let page = page.unwrap();
        assert!(page.changes.len() <= MAX_CHANGES);
        changes.extend(page.changes);
        answers += 1;
        cursor = page.next;
        if cursor.is_none() {
            return (changes, answers);
        }
    }
}

#[tokio::test]
async fn what_came_went_and_changed_is_told_and_nothing_else() {
    let folders = Folders::new("changes");
    let app = app(&folders).await;
    let job = add_job(&app.store, 1).await;
    let before = vec![
        below("changed", b"old"),
        below("gone", b"old"),
        link("link", "/a"),
        below("rights", b"old"),
        below("same", b"old"),
        below("turned", b"old"),
    ];
    let mut rights = below("rights", b"old");
    rights.mode = Some(0o777);
    rights.modified_ns += 1;
    let after = vec![
        below("added", b"newer"),
        below("changed", b"newer"),
        link("link", "/b"),
        rights,
        below("same", b"old"),
        folder("/home/me/turned"),
        folder("/home/me/turned/in"),
    ];
    let first = list(&app, job, vec![[home(), before].concat()]).await;
    let second = list(&app, job, vec![[home(), after].concat()]).await;
    let (changes, answers) = all(&app, first, second).await;
    assert_eq!(answers, 1);
    let told: Vec<_> = changes
        .iter()
        .map(|change| (&change.path[9..], change.what, change.size_before))
        .collect();
    assert_eq!(
        told,
        [
            ("added", ChangeKind::Added, None),
            ("changed", ChangeKind::Changed, Some(3)),
            ("gone", ChangeKind::Removed, None),
            ("link", ChangeKind::Changed, None),
            ("turned", ChangeKind::Changed, Some(3)),
            ("turned/in", ChangeKind::Added, None),
        ]
    );
    close(app).await;
}

#[tokio::test]
async fn many_changes_come_in_pieces_without_a_gap() {
    let folders = Folders::new("changes-many");
    let app = app(&folders).await;
    let job = add_job(&app.store, 1).await;
    // Pages are cut elsewhere in the second backup, and every third file is gone.
    let names: Vec<String> = (0..2600).map(|index| format!("{index:05}")).collect();
    let pages = |names: Vec<&String>, len: usize, content: &'static [u8]| {
        let pages = names.chunks(len).map(|names| {
            names
                .iter()
                .map(|name| below(name, content))
                .collect::<Vec<_>>()
        });
        std::iter::once(home()).chain(pages).collect::<Vec<_>>()
    };
    let first = list(&app, job, pages(names.iter().collect(), 100, b"old")).await;
    let kept: Vec<&String> = names
        .iter()
        .enumerate()
        .filter(|(index, _)| index % 3 != 0)
        .map(|(_, name)| name)
        .collect();
    let second = list(&app, job, pages(kept, 70, b"newer")).await;
    let (changes, answers) = all(&app, first, second).await;
    assert_eq!(answers, 6);
    let paths: Vec<&str> = changes.iter().map(|change| &change.path[9..]).collect();
    assert_eq!(paths, names.iter().map(String::as_str).collect::<Vec<_>>());
    let gone = changes
        .iter()
        .filter(|change| change.what == ChangeKind::Removed);
    assert_eq!(gone.count(), names.len().div_ceil(3));
    close(app).await;
}

#[tokio::test]
async fn one_answer_reads_a_bounded_part_of_the_lists() {
    let folders = Folders::new("changes-bounded");
    let app = app(&folders).await;
    let job = add_job(&app.store, 1).await;
    // Only the rights differ, so there is nothing to tell in all of it.
    let pages = |mode: u32| {
        let pages = (0..120).map(|index| {
            let mut entry = below(&format!("{index:05}"), b"old");
            entry.mode = Some(mode);
            vec![entry]
        });
        std::iter::once(home()).chain(pages).collect::<Vec<_>>()
    };
    let first = list(&app, job, pages(0o600)).await;
    let second = list(&app, job, pages(0o644)).await;
    let page = app
        .store
        .changes(Person::Admin, first, second, None)
        .await
        .unwrap();
    assert!(page.changes.is_empty() && page.next.is_some());
    let (changes, answers) = all(&app, first, second).await;
    assert_eq!((changes.len(), answers), (0, 3));
    // Shared pages cost nothing.
    let third = list(&app, job, pages(0o644)).await;
    assert_eq!(all(&app, second, third).await, (vec![], 1));
    close(app).await;
}

#[tokio::test]
async fn only_an_older_and_a_newer_backup_of_one_job_are_compared() {
    let folders = Folders::new("changes-errors");
    let app = app(&folders).await;
    let job = add_job(&app.store, 1).await;
    let first = back_up(&app.store, job, &[b"a"]).await;
    let second = back_up(&app.store, job, &[b"b"]).await;
    let other = back_up(&app.store, add_job(&app.store, 2).await, &[b"c"]).await;
    let refused = async |since, snapshot| {
        let changes = app.store.changes(Person::Admin, since, snapshot, None);
        changes.await.unwrap_err()
    };
    for (since, snapshot) in [(second, first), (first, first), (first, other)] {
        let error = refused(since, snapshot).await;
        assert!(matches!(error, StoreError::NotComparable), "{error}");
    }
    assert!(matches!(
        refused(first, other + 9).await,
        StoreError::NoSnapshot(_)
    ));
    for page in folders.files("pages") {
        std::fs::write(page, [1; 60]).unwrap();
    }
    assert!(refused(first, second).await.is_damage());
    close(app).await;
}

#[tokio::test]
async fn the_web_interface_hears_the_right_errors() {
    let server = Server::start("changes-http").await;
    let cookie = server.set_up().await;
    let job = add_job(&server.app.store, 1).await;
    let first = back_up(&server.app.store, job, &[b"a"]).await;
    let second = back_up(&server.app.store, job, &[b"bb"]).await;
    let get = async |path: String| server.web("GET", &path, &cookie, Value::Null).await;
    let changes = get(format!("/snapshots/{second}/changes?since={first}")).await;
    assert_eq!(
        changes.body,
        json!({
            "changes": [{
                "path": "/home/me/00000.txt", "what": "changed", "type": "file", "size": 2,
                "size_before": 1, "modified_ns": 1_700_000_000_123_456_789_i64
            }],
            "next": null
        })
    );
    let wrong = get(format!("/snapshots/{first}/changes?since={second}")).await;
    assert_eq!((wrong.status, wrong.code()), (422, "snapshots"));
    assert_eq!(
        get(format!("/snapshots/9/changes?since={first}"))
            .await
            .status,
        404
    );
    sqlx::query("UPDATE jobs SET settings = json_set(settings, '$.image', json('{}'))")
        .execute(&server.app.store.pool())
        .await
        .unwrap();
    let image = get(format!("/snapshots/{second}/changes?since={first}")).await;
    assert_eq!((image.status, image.code()), (409, "content"));
    server.stop().await;
}
