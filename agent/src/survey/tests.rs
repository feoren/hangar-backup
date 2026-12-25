use std::fs;

use hangar_backup_protocol::measure::PatternGroup;

use super::*;
use crate::testutil::TempDir;

fn tree(name: &str) -> (TempDir, String, Private) {
    let dir = TempDir::new(name);
    let root = dir.path().join("data");
    let agent = root.join("agent");
    fs::create_dir_all(&agent).unwrap();
    fs::write(agent.join("access.json"), b"token").unwrap();
    fs::write(root.join("a"), b"1234").unwrap();
    fs::create_dir_all(root.join("cache")).unwrap();
    fs::write(root.join("cache/b"), b"12").unwrap();
    let path = crate::paths::to_protocol(&root).unwrap();
    let private = Private::new(&[agent]).unwrap();
    (dir, path, private)
}

fn names(entries: &[CoverEntry], root: &str) -> Vec<String> {
    let name = |entry: &CoverEntry| entry.path[root.len()..].to_owned();
    entries.iter().map(name).collect()
}

#[test]
fn a_group_counts_what_lies_in_a_folder_it_names_and_the_agents_own_files_are_unreadable() {
    let (_dir, root, private) = tree("survey-measure");
    let request = MeasureRequest {
        paths: vec![root],
        excludes: Vec::new(),
        groups: vec![PatternGroup {
            id: "cache".into(),
            patterns: vec!["cache".into()],
        }],
    };
    let answer = Arc::new(Mutex::new(nothing_measured(&request)));
    measure(&request, &private, &answer, &|| false);
    let answer = lock(&answer).clone();
    assert_eq!((answer.files, answer.bytes), (2, 6));
    assert_eq!((answer.groups[0].files, answer.groups[0].bytes), (1, 2));
    // The agent's folder is not looked into and said to be.
    assert_eq!((answer.unreadable, answer.partial), (1, false));
}

#[test]
fn a_listing_names_files_in_order_and_says_what_it_leaves_out() {
    let (_dir, root, private) = tree("survey-list");
    let mut entries = Vec::new();
    let mut send = |page: Vec<CoverEntry>| {
        entries.extend(page);
        Ok(())
    };
    let listed = list(&root, &private, &mut send, &|| false);
    assert_eq!(
        listed,
        Listed {
            unreadable: 1,
            partial: false
        }
    );
    assert_eq!(
        names(&entries, &root),
        ["/a", "/agent/access.json", "/cache/b"]
    );
    assert_eq!(entries[1].found, CoverFound::Unreadable);
    assert!(matches!(entries[0].found, CoverFound::File { size: 4, .. }));
}

#[test]
fn a_walk_that_is_stopped_is_a_partial_one() {
    let (_dir, root, private) = tree("survey-stopped");
    let mut send = |_| Ok(());
    assert!(list(&root, &private, &mut send, &|| true).partial);
    let mut gone = |_| Err(Stopped);
    assert!(list(&root, &private, &mut gone, &|| false).partial);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_count_ahead_is_noted_only_when_it_is_whole() {
    let (dir, root, _) = tree("survey-ahead");
    let shared = Arc::new(Shared::default());
    let agent = dir.path().join("data/agent");
    let ahead = Ahead::count(shared.clone(), vec![root], Vec::new(), vec![agent]);
    for _ in 0..200 {
        if shared.expected().is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    drop(ahead);
    assert_eq!(shared.expected(), Some(Counted { files: 2, bytes: 6 }));
}
