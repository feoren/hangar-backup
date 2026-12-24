//! Looking for names through a whole snapshot: found in any case, in the order of the list, in
//! answers of limited size, and fast enough for large lists.

use std::time::Instant;

use hangar_backup_protocol::{Entry, RunState};
use hangar_backup_server::person::Person;
use hangar_backup_server::store::{Search, Store, SEARCH_PAGES};

mod common;
use common::backups::*;

/// One snapshot whose list is `pages`, each a page of its own, below the folders of [`home`].
async fn snapshot(store: &Store, token: u8, pages: Vec<Vec<Entry>>) -> i64 {
    let run = start(store, add_job(store, token).await).await;
    put(store, run, b"x").await.unwrap();
    let count = u32::try_from(pages.len()).unwrap();
    for (number, entries) in pages.into_iter().enumerate() {
        let page = u32::try_from(number).unwrap();
        store.put_page(run, page, entries).await.unwrap();
    }
    store
        .finish_run(run, end(RunState::Succeeded, count))
        .await
        .unwrap();
    run.run
}

fn search<'a>(
    text: &'a str,
    folder: Option<&'a str>,
    after: Option<&'a str>,
    limit: usize,
) -> Search<'a> {
    Search {
        text,
        folder,
        after,
        limit,
    }
}

fn paths(entries: &[Entry]) -> Vec<&str> {
    entries.iter().map(|entry| entry.path.as_str()).collect()
}

#[tokio::test]
async fn names_are_found_in_any_case_below_any_folder() {
    let folders = Folders::new("search-names");
    let store = folders.open().await.unwrap();
    let entries = [
        home(),
        vec![
            file("/home/me/Bericht (wiederhergestellt).docx", &[b"x"]),
            folder("/home/me/Berichte"),
            file("/home/me/Berichte/Q1 bericht.pdf", &[b"x"]),
            file("/home/me/Berichte/notes.txt", &[b"x"]),
            file("/home/me/Berichte/ÄRGER.md", &[b"x"]),
            file("/home/me/bericht-ordner.txt", &[b"x"]),
            file("/home/me/Ärger.txt", &[b"x"]),
        ],
    ]
    .concat();
    let snapshot = snapshot(&store, 1, vec![entries]).await;
    let all = async |text, folder, after, limit| {
        let found = store.search(Person::Admin, snapshot, search(text, folder, after, limit));
        found.await.unwrap()
    };

    let found = all("BERICHT", None, None, 10).await;
    assert_eq!(
        paths(&found.entries),
        [
            "/home/me/Bericht (wiederhergestellt).docx",
            "/home/me/Berichte",
            "/home/me/Berichte/Q1 bericht.pdf",
            "/home/me/bericht-ordner.txt",
        ]
    );
    assert_eq!(found.next, None);
    // Not the path, only the name: no name holds a slash.
    assert!(all("me/ber", None, None, 10).await.entries.is_empty());
    // Not only ASCII: lower and upper case of other letters count the same.
    let found = all("ärger", None, None, 10).await;
    assert_eq!(
        paths(&found.entries),
        ["/home/me/Berichte/ÄRGER.md", "/home/me/Ärger.txt"]
    );
    let found = all(".TXT", Some("/home/me/Berichte"), None, 10).await;
    assert_eq!(paths(&found.entries), ["/home/me/Berichte/notes.txt"]);
    assert!(store
        .search(
            Person::Admin,
            snapshot,
            search("x", Some("/home/me/Ärger.txt"), None, 1)
        )
        .await
        .is_err());
    assert!(store
        .search(
            Person::Admin,
            snapshot,
            search("x", Some("/nowhere"), None, 1)
        )
        .await
        .is_err());
    assert!(store
        .search(Person::Admin, 99, search("x", None, None, 1))
        .await
        .is_err());
}

#[tokio::test]
async fn a_long_answer_comes_in_pieces_that_add_up() {
    let folders = Folders::new("search-pieces");
    let store = folders.open().await.unwrap();
    let files: Vec<Entry> = (0..25)
        .map(|number| file(&format!("/home/me/{number:02}.txt"), &[b"x"]))
        .collect();
    let snapshot = snapshot(&store, 1, vec![home(), files]).await;
    let mut seen = Vec::new();
    let mut after: Option<String> = None;
    let mut answers = 0;
    loop {
        let found = store
            .search(
                Person::Admin,
                snapshot,
                search("TXT", None, after.as_deref(), 10),
            )
            .await
            .unwrap();
        answers += 1;
        seen.extend(found.entries.into_iter().map(|entry| entry.path));
        match found.next {
            Some(next) => after = Some(next),
            None => break,
        }
    }
    assert_eq!(answers, 3);
    let expected: Vec<String> = (0..25)
        .map(|number| format!("/home/me/{number:02}.txt"))
        .collect();
    assert_eq!(seen, expected);
}

#[tokio::test]
async fn one_answer_reads_only_so_many_pages_and_says_where_to_go_on() {
    let folders = Folders::new("search-budget");
    let store = folders.open().await.unwrap();
    // One file on each page, and the only one that matches on the last.
    let total = usize::try_from(SEARCH_PAGES).unwrap() * 2 + 3;
    let mut pages = vec![home()];
    for number in 0..total {
        let name = match number == total - 1 {
            true => "/home/me/zz-needle.txt".to_owned(),
            false => format!("/home/me/f{number:04}.txt"),
        };
        pages.push(vec![file(&name, &[b"x"])]);
    }
    let snapshot = snapshot(&store, 1, pages).await;
    let mut answers = 0;
    let mut after: Option<String> = None;
    let found = loop {
        let found = store
            .search(
                Person::Admin,
                snapshot,
                search("needle", None, after.as_deref(), 5),
            )
            .await
            .unwrap();
        answers += 1;
        match (found.entries.is_empty(), found.next.clone()) {
            (true, Some(next)) => after = Some(next),
            _ => break found,
        }
    };
    assert_eq!(answers, 3, "50 pages, 50 pages, then the rest");
    assert_eq!(paths(&found.entries), ["/home/me/zz-needle.txt"]);
    assert_eq!(found.next, None);
}

/// The cost of a search through a snapshot of `HANGAR_SEARCH_ENTRIES` entries (200,000 by
/// default): `cargo test -p hangar-backup-server --release --test search -- --ignored --nocapture`.
#[tokio::test]
#[ignore = "a measurement, not a check"]
async fn how_long_a_search_takes_through_a_large_list() {
    let wanted: usize = std::env::var("HANGAR_SEARCH_ENTRIES")
        .ok()
        .and_then(|text| text.parse().ok())
        .unwrap_or(200_000);
    let folders = Folders::new("search-large");
    let store = folders.open().await.unwrap();
    let run = start(&store, add_job(&store, 1).await).await;
    put(&store, run, b"x").await.unwrap();
    // Folders of 100 files, 2000 entries to a page, like an agent's pages.
    let mut page = home();
    let (mut pages, mut made) = (0u32, 0usize);
    let mut folder_number = 0;
    while made < wanted {
        let name = format!("/home/me/dir{folder_number:06}");
        folder_number += 1;
        let mut group = vec![folder(&name)];
        for number in 0..100 {
            let path = format!("{name}/Document number {number:03} of the year 2026.txt");
            group.push(file(&path, &[b"x", b"x", b"x"]));
        }
        made += group.len();
        if page.len() + group.len() > 2000 {
            store
                .put_page(run, pages, std::mem::take(&mut page))
                .await
                .unwrap();
            pages += 1;
        }
        page.extend(group);
    }
    store.put_page(run, pages, page).await.unwrap();
    pages += 1;
    store
        .finish_run(run, end(RunState::Succeeded, pages))
        .await
        .unwrap();
    println!("{made} entries on {pages} pages");
    for (what, text, limit) in [
        ("first hits, 100 wanted", "number 042 of", 100),
        ("no hit at all, one answer", "no such name", 100),
    ] {
        let started = Instant::now();
        let mut answers = 0;
        let mut hits = 0;
        let mut after: Option<String> = None;
        loop {
            let found = store
                .search(
                    Person::Admin,
                    run.run,
                    search(text, None, after.as_deref(), limit),
                )
                .await
                .unwrap();
            answers += 1;
            hits += found.entries.len();
            match found.next {
                // The first kind stops after one answer: the interface asks for more only when
                // somebody scrolls.
                Some(_) if hits >= limit => break,
                Some(next) => after = Some(next),
                None => break,
            }
        }
        let elapsed = started.elapsed();
        println!("{what}: {answers} answers, {hits} hits, {elapsed:?} in all");
    }
    let started = Instant::now();
    let mut answers = 0;
    let mut after: Option<String> = None;
    loop {
        let found = store
            .search(
                Person::Admin,
                run.run,
                search("no such name", None, after.as_deref(), 100),
            )
            .await
            .unwrap();
        answers += 1;
        match found.next {
            Some(next) => after = Some(next),
            None => break,
        }
    }
    println!(
        "whole list, no hit: {answers} answers, {:?} in all",
        started.elapsed()
    );
}

#[tokio::test]
async fn many_searches_at_once_all_get_their_answer() {
    let folders = Folders::new("search-many");
    let store = std::sync::Arc::new(folders.open().await.unwrap());
    let files: Vec<Entry> = (0..50)
        .map(|number| file(&format!("/home/me/{number:02}.txt"), &[b"x"]))
        .collect();
    let snapshot = snapshot(&store, 1, vec![home(), files]).await;
    let mut tasks = tokio::task::JoinSet::new();
    for number in 0..12 {
        let store = store.clone();
        tasks.spawn(async move {
            let text = format!("{:02}.", number * 4);
            let found = store
                .search(Person::Admin, snapshot, search(&text, None, None, 10))
                .await;
            (text, found.unwrap().entries.len())
        });
    }
    while let Some(done) = tasks.join_next().await {
        let (text, found) = done.unwrap();
        assert_eq!(found, 1, "{text}");
    }
}
