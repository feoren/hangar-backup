//! Measuring folders and checking before deleting, with the agent and the real server together.

use std::fs;
use std::time::{Duration, SystemTime};

use hangar_backup_protocol::measure::{
    CoverAnswer, MeasureAnswer, MeasureRequest, PatternGroup, UncoveredWhy,
};
use hangar_backup_protocol::RunState;
use hangar_backup_server::jobs::JobsError;
use hangar_backup_server::measure::{Asked, MeasureError};

mod support;
use support::real::*;
use support::{settings, Agent, TempDir};

/// The server offers it only once the agent has said with its first poll that it can.
async fn measure(server: &Server, request: &MeasureRequest) -> MeasureAnswer {
    let device = server.app.devices.list(0).await.unwrap()[0].id;
    for _ in 0..200 {
        match server.app.measure_folders(device, request.clone()).await {
            Ok(Asked::Answered(answer)) => return answer,
            Err(MeasureError::Jobs(JobsError::Unsupported)) => {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            other => panic!("{other:?}"),
        }
    }
    panic!("the agent never said that it can measure");
}

async fn cover(server: &Server, path: &str) -> CoverAnswer {
    let device = server.app.devices.list(0).await.unwrap()[0].id;
    // As `measure`: offered only once the agent has said that it can.
    for _ in 0..200 {
        match server.app.cover(device, path.to_owned()).await {
            Ok(Asked::Answered(answer)) => return answer,
            Err(MeasureError::Jobs(JobsError::Unsupported)) => {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            other => panic!("{other:?}"),
        }
    }
    panic!("the agent never said that it can check");
}

fn uncovered(answer: &CoverAnswer) -> Vec<(String, UncoveredWhy)> {
    let named = answer.uncovered.iter();
    named.map(|one| (one.path.clone(), one.why)).collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_measure_counts_what_a_job_would_take_and_what_a_group_would_save() {
    let dir = TempDir::new("measure");
    let root = dir.path();
    let source = root.join("source");
    write(&source.join("a.txt"), b"12345");
    write(&source.join("skip.tmp"), b"excluded by the job");
    write(&source.join("node_modules/x/y.js"), &[0; 100]);
    write(&source.join("sub/logs/a.log"), &[0; 7]);
    let server = Server::start(root, "127.0.0.1:0").await;
    server.connect(root).await;
    let agent = Agent::start(settings(&root.join("agent")));
    let group = |id: &str, pattern: &str| PatternGroup {
        id: id.into(),
        patterns: vec![pattern.into()],
    };
    let mut request = MeasureRequest {
        paths: vec![dir.protocol("source")],
        excludes: vec!["*.tmp".into()],
        groups: vec![
            group("deps", "node_modules"),
            group("logs", "**/logs/*.log"),
            group("none", "*.nothing"),
        ],
    };

    let answer = measure(&server, &request).await;
    assert_eq!((answer.files, answer.bytes), (3, 112));
    assert_eq!((answer.unreadable, answer.partial), (0, false));
    let groups: Vec<_> = answer
        .groups
        .iter()
        .map(|group| (group.id.as_str(), group.files, group.bytes))
        .collect();
    assert_eq!(groups, [("deps", 1, 100), ("logs", 1, 7), ("none", 0, 0)]);
    assert_eq!(answer.bytes_per_second, None);

    // A path that is not there is told, not counted as empty.
    request.paths.push(dir.protocol("gone"));
    assert_eq!(measure(&server, &request).await.unreadable, 1);

    let device = server.app.devices.list(0).await.unwrap()[0].id;
    for bad in [vec!["relative".to_owned()], Vec::new()] {
        request.paths = bad;
        let refused = server.app.measure_folders(device, request.clone()).await;
        assert!(matches!(refused, Err(MeasureError::Jobs(JobsError::Paths))));
    }
    request.paths = vec![dir.protocol("source")];
    request.groups = vec![group("same", "a"), group("same", "b")];
    let refused = server.app.measure_folders(device, request).await;
    assert!(matches!(
        refused,
        Err(MeasureError::Jobs(JobsError::Settings(_)))
    ));

    agent.stop().await.unwrap();
    server.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn only_what_is_in_a_backup_just_as_it_is_counts_as_backed_up() {
    let dir = TempDir::new("cover");
    let root = dir.path();
    let source = root.join("source");
    // More than one page of the answer of the device.
    for n in 0..1200 {
        write(&source.join(format!("many/{n}.txt")), b"same");
    }
    write(&source.join("changes.txt"), b"before");
    write(&source.join("touched.txt"), b"time");
    write(&source.join("skip.tmp"), b"excluded");
    write(&source.join("z/last.txt"), b"last");
    let server = Server::start(root, "127.0.0.1:0").await;
    server.connect(root).await;
    let agent = Agent::start(settings(&root.join("agent")));
    let path = dir.protocol("source");
    let job = server.job(vec![path.clone()], vec!["*.tmp".into()]).await;

    let before = cover(&server, &path).await;
    assert_eq!((before.files, before.covered), (1204, 0));
    assert!(before.snapshots.is_empty());
    assert_eq!(before.uncovered.len(), 200, "no more are named");

    let snapshot = server.back_up(job).await;
    let run = &server.app.jobs.runs(Default::default()).await.unwrap()[0];
    assert_eq!(run.state, RunState::Succeeded);
    let all = cover(&server, &path).await;
    assert_eq!((all.files, all.covered), (1204, 1203));
    assert_eq!((all.unreadable, all.partial), (0, false));
    assert_eq!(
        uncovered(&all),
        [(format!("{path}/skip.tmp"), UncoveredWhy::Missing)]
    );
    assert_eq!(all.snapshots.len(), 1);
    assert_eq!(all.snapshots[0].snapshot_id, snapshot);
    assert_eq!(all.snapshots[0].job_name, "Test");
    assert!(!all.snapshots[0].kept);

    let inside = cover(&server, &format!("{path}/many")).await;
    assert_eq!(
        (inside.files, inside.covered, inside.bytes),
        (1200, 1200, 4800)
    );
    let one = cover(&server, &format!("{path}/z/last.txt")).await;
    assert_eq!((one.files, one.covered, one.partial), (1, 1, false));

    write(&source.join("changes.txt"), b"after, and longer");
    let touched = fs::File::options()
        .write(true)
        .open(source.join("touched.txt"))
        .unwrap();
    touched
        .set_modified(SystemTime::now() - Duration::from_secs(3600))
        .unwrap();
    drop(touched);
    write(&source.join("new.txt"), b"new");
    let changed = cover(&server, &path).await;
    assert_eq!((changed.files, changed.covered), (1205, 1201));
    assert_eq!(
        uncovered(&changed),
        [
            (format!("{path}/changes.txt"), UncoveredWhy::Changed),
            (format!("{path}/new.txt"), UncoveredWhy::Missing),
            (format!("{path}/skip.tmp"), UncoveredWhy::Missing),
            (format!("{path}/touched.txt"), UncoveredWhy::Changed),
        ]
    );

    // A damaged backup proves nothing.
    let damaged = [snapshot].into_iter().collect();
    server
        .app
        .store
        .set_damaged_snapshots(&damaged)
        .await
        .unwrap();
    let damaged = cover(&server, &path).await;
    assert_eq!(damaged.covered, 0);
    assert!(damaged.snapshots.is_empty());

    let device = server.app.devices.list(0).await.unwrap()[0].id;
    let gone = server.app.cover(device, dir.protocol("gone")).await;
    assert!(matches!(gone, Ok(Asked::Refused)), "{gone:?}");

    agent.stop().await.unwrap();
    server.stop().await;
}
