//! The search over all backups of a device: each path once, with its newest backup, whatever happens
//! between two answers.

use std::collections::HashSet;

use hangar_backup_protocol::ease::FoundFile;
use hangar_backup_protocol::{Entry, RunState};
use hangar_backup_server::person::Person;
use hangar_backup_server::store::{NewRun, Store, StoreError};
use serde_json::Value;

mod common;
use common::backups::*;
use common::Server;

async fn list(store: &Store, job: NewRun, pages: Vec<Vec<Entry>>) -> i64 {
    let run = start(store, job).await;
    put(store, run, b"x").await.unwrap();
    let count = u32::try_from(pages.len()).unwrap();
    for (number, page) in (0..).zip(pages) {
        store.put_page(run, number, page).await.unwrap();
    }
    let end = end(RunState::Succeeded, count);
    store.finish_run(run, end).await.unwrap();
    run.run
}

/// The page with the files `from` to `to`.
fn files(from: usize, to: usize) -> Vec<Entry> {
    let names = (from..to).map(|index| format!("/home/me/{index:05}.txt"));
    names.map(|path| file(&path, &[b"x"])).collect()
}

/// Everything, and how many answers that took.
async fn all(store: &Store, device: i64, text: &str) -> (Vec<FoundFile>, usize) {
    go_on(store, device, text, None).await
}

async fn go_on(
    store: &Store,
    device: i64,
    text: &str,
    mut cursor: Option<String>,
) -> (Vec<FoundFile>, usize) {
    let (mut found, mut answers) = (Vec::new(), 0);
    loop {
        let search = store.search_device(Person::Admin, device, text, cursor.as_deref());
        let page = search.await.unwrap();
        assert!(page.found.len() <= 200 && page.searched <= page.total);
        found.extend(page.found);
        answers += 1;
        cursor = page.next;
        if cursor.is_none() {
            assert_eq!(page.searched, page.total);
            return (found, answers);
        }
    }
}

#[tokio::test]
async fn a_path_is_told_once_with_the_newest_backup_that_has_it() {
    let folders = Folders::new("find");
    let store = folders.open().await.unwrap();
    let job = add_job(&store, 1).await;
    let both = [home(), files(0, 2)].concat();
    let first = list(&store, job, vec![both]).await;
    let one = [home(), files(1, 2), vec![folder("/home/me/TXT")]].concat();
    let second = list(&store, job, vec![one]).await;
    // Another job of the device, and another device.
    let other = NewRun {
        job: sqlx::query_scalar(
            "INSERT INTO jobs (device_id, settings) SELECT device_id, settings FROM jobs
             RETURNING id",
        )
        .fetch_one(&store.pool())
        .await
        .unwrap(),
        ..job
    };
    let third = list(&store, other, vec![[home(), files(5, 6)].concat()]).await;
    let stranger = add_job(&store, 2).await;
    list(&store, stranger, vec![[home(), files(7, 8)].concat()]).await;

    let (found, _) = all(&store, job.device, " TXT".trim()).await;
    let told: Vec<_> = found
        .iter()
        .map(|found| (&found.path[9..], found.snapshot_id, found.in_newest))
        .collect();
    assert_eq!(
        told,
        [
            ("00005.txt", third, true),
            ("00001.txt", second, true),
            ("TXT", second, true),
            ("00000.txt", first, false),
        ]
    );
    assert_eq!((found[0].job_id, found[3].job_id), (other.job, job.job));
    assert!(all(&store, job.device, "nothing").await.0.is_empty());
    let unknown = store
        .search_device(Person::Admin, 99, "a", None)
        .await
        .unwrap_err();
    assert!(matches!(unknown, StoreError::NotListed));
    for wrong in ["", "1.2", "a.b.c.d.e.f"] {
        let error = store
            .search_device(Person::Admin, job.device, "a", Some(wrong))
            .await;
        assert!(matches!(error.unwrap_err(), StoreError::Cursor), "{wrong}");
    }
    store.close().await;
}

#[tokio::test]
async fn shared_pages_are_read_once() {
    let folders = Folders::new("find-shared");
    let store = folders.open().await.unwrap();
    let job = add_job(&store, 1).await;
    let mut pages: Vec<_> = std::iter::once(home())
        .chain((0..60).map(|page| files(page * 10, page * 10 + 10)))
        .collect();
    let mut newest = 0;
    for backup in 0..30 {
        // Each has a file of its own at the end.
        pages.truncate(61);
        pages.push(files(1000 + backup, 1001 + backup));
        newest = list(&store, job, pages.clone()).await;
    }
    let (found, answers) = all(&store, job.device, ".txt").await;
    let paths: HashSet<_> = found.iter().map(|found| &found.path).collect();
    assert_eq!((found.len(), paths.len()), (630, 630));
    // 62 pages and 29 more at 50 for each answer, and 200 names for each.
    assert!(answers <= 5, "{answers}");
    let gone = found.iter().filter(|found| !found.in_newest).count();
    assert_eq!(gone, 29);
    assert!(found[..600].iter().all(|found| found.snapshot_id == newest));
    store.close().await;
}

#[tokio::test]
async fn a_backup_deleted_or_made_in_between_breaks_nothing() {
    let folders = Folders::new("find-deleted");
    let store = folders.open().await.unwrap();
    let job = add_job(&store, 1).await;
    let pages = |extra: usize| {
        vec![
            home(),
            files(0, 150),
            files(150, 300),
            files(extra, extra + 1),
        ]
    };
    let first = list(&store, job, pages(900)).await;
    let second = list(&store, job, pages(901)).await;
    let begin = store
        .search_device(Person::Admin, job.device, ".txt", None)
        .await
        .unwrap();
    assert_eq!(begin.found.len(), 200);
    assert!(begin.found.iter().all(|found| found.snapshot_id == second));
    store.delete_snapshot(second).await.unwrap();
    let later = list(&store, job, pages(902)).await;
    let (rest, _) = go_on(&store, job.device, ".txt", begin.next.clone()).await;
    let paths: HashSet<_> = begin
        .found
        .iter()
        .chain(&rest)
        .map(|found| &found.path)
        .collect();
    assert_eq!(paths.len(), begin.found.len() + rest.len(), "none twice");
    assert_eq!(paths.len(), 301, "none missing but what was deleted");
    assert!(rest.iter().all(|found| found.snapshot_id == first));
    assert_ne!(first, later);

    // Asked twice, the same answer comes twice.
    let again = store.search_device(Person::Admin, job.device, ".txt", begin.next.as_deref());
    let again = again.await.unwrap();
    assert_eq!(again.found, rest);
    store.close().await;
}

#[tokio::test]
async fn a_damaged_list_is_passed_over_and_said() {
    let folders = Folders::new("find-damaged");
    let store = folders.open().await.unwrap();
    let job = add_job(&store, 1).await;
    list(&store, job, vec![[home(), files(0, 1)].concat()]).await;
    let sound = folders.files("pages");
    list(&store, job, vec![[home(), files(1, 2)].concat()]).await;
    let search = store
        .search_device(Person::Admin, job.device, "txt", None)
        .await
        .unwrap();
    assert!(!search.incomplete);
    for page in folders.files("pages") {
        if !sound.contains(&page) {
            std::fs::write(page, [1; 60]).unwrap();
        }
    }
    let search = store
        .search_device(Person::Admin, job.device, "txt", None)
        .await
        .unwrap();
    assert!(search.incomplete);
    assert_eq!(search.found.len(), 1);
    store.close().await;
}

#[tokio::test]
async fn the_newer_backup_is_looked_up_with_an_index() {
    let folders = Folders::new("find-plan");
    let store = folders.open().await.unwrap();
    let plan: Vec<(i64, i64, i64, String)> = sqlx::query_as(
        "EXPLAIN QUERY PLAN SELECT page FROM run_pages WHERE run_id = 5 AND page >= 0
           AND NOT EXISTS (SELECT 1 FROM run_pages AS later CROSS JOIN runs ON runs.id = later.run_id
             WHERE later.object = run_pages.object AND later.run_id > 5 AND later.run_id <= 9
               AND device_id = 1 AND has_snapshot = 1)",
    )
    .fetch_all(&store.pool())
    .await
    .unwrap();
    let plan: Vec<_> = plan.into_iter().map(|row| row.3).collect();
    let used = plan.iter().any(|step| {
        step.contains("later USING COVERING INDEX run_pages_by_object (object=? AND run_id>?")
    });
    assert!(used, "{plan:?}");
    store.close().await;
}

#[tokio::test]
async fn the_web_interface_gets_it_in_pieces() {
    let server = Server::start("find-http").await;
    let cookie = server.set_up().await;
    let job = add_job(&server.app.store, 1).await;
    list(&server.app.store, job, vec![home(), files(0, 250)]).await;
    let get = async |path: &str| {
        let path = format!("/devices/{}/search{path}", job.device);
        server.web("GET", &path, &cookie, Value::Null).await
    };
    let first = get("?q=.TXT").await.body;
    assert_eq!(first["found"].as_array().unwrap().len(), 200);
    assert_eq!(first["found"][0]["type"], "file");
    let next = first["next"].as_str().unwrap();
    assert!(!next.contains('/'), "a cursor stands in logs of proxies");
    let rest = get(&format!("?q=.txt&cursor={next}")).await.body;
    assert_eq!(rest["found"].as_array().unwrap().len(), 50);
    assert_eq!(
        (&rest["next"], &rest["incomplete"]),
        (&Value::Null, &false.into())
    );
    for wrong in ["?q=", "?q=a&cursor=x"] {
        let answer = get(wrong).await;
        assert_eq!((answer.status, answer.code()), (422, "query"), "{wrong}");
    }
    let unknown = server.web("GET", "/devices/99/search?q=a", &cookie, Value::Null);
    assert_eq!(unknown.await.status, 404);
    server.stop().await;
}
