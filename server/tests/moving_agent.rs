//! The move to a new computer from beginning to end with the real agent on both: backed up on the
//! old one, restored under another name on the new one, compared, and backed up from there.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

use hangar_backup_agent::{ServiceError, Settings};
use hangar_backup_protocol::agent::CommandResult;
use hangar_backup_protocol::ease::{MoveRequest, MovedFolder};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;

#[path = "common/place.rs"]
mod place;
#[allow(dead_code)]
#[path = "../../agent/tests/support/real.rs"]
mod real;
use real::*;

/// The agent starts only in a folder that others cannot change; below the test folders they could.
fn settings(dir: &Path) -> Settings {
    #[cfg(windows)]
    if dir.exists() {
        close_to_others(dir);
    }
    Settings::new(dir.to_owned())
}

#[cfg(windows)]
fn close_to_others(folder: &Path) {
    let user = format!(
        "{}\\{}",
        std::env::var("USERDOMAIN").unwrap(),
        std::env::var("USERNAME").unwrap()
    );
    let closed = std::process::Command::new("icacls")
        .arg(folder)
        .args(["/inheritance:r", "/grant:r"])
        .args(["*S-1-5-18:(OI)(CI)F", "*S-1-5-32-544:(OI)(CI)F"])
        .arg(format!("{user}:(OI)(CI)F"))
        .output()
        .unwrap();
    assert!(closed.status.success());
}

struct Agent {
    stop: oneshot::Sender<()>,
    task: JoinHandle<Result<(), ServiceError>>,
}

impl Agent {
    /// The agent of the computer whose files lie in this folder.
    async fn start(server: &Server, computer: &Path) -> Self {
        fs::create_dir_all(computer).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            fs::set_permissions(computer, fs::Permissions::from_mode(0o700)).unwrap();
        }
        server.connect(computer).await;
        let settings = settings(&computer.join("agent"));
        let (stop, stopped) = oneshot::channel::<()>();
        let task = tokio::spawn(async move {
            hangar_backup_agent::run(&settings, async {
                let _ = stopped.await;
            })
            .await
        });
        Self { stop, task }
    }

    async fn stop(self) {
        let _ = self.stop.send(());
        let wait = Duration::from_secs(30);
        let ended = tokio::time::timeout(wait, self.task).await;
        ended.expect("the agent did not stop").unwrap().unwrap();
    }
}

fn root(test: &str) -> PathBuf {
    let root = place::place(test);
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    root.canonicalize().unwrap()
}

fn protocol(path: &Path) -> String {
    hangar_backup_agent::paths::to_protocol(path).unwrap()
}

/// A file with a time of its own, which a copy made now could not have.
fn write(path: &Path, content: &[u8], seconds: u64) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, content).unwrap();
    let file = fs::File::options().write(true).open(path).unwrap();
    let time = UNIX_EPOCH + Duration::new(seconds, 123_456_700);
    file.set_modified(time).unwrap();
}

fn things(folder: &Path) -> BTreeMap<String, Thing> {
    let mut things = BTreeMap::new();
    on_disk(folder, "", &mut things);
    things
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_computer_has_the_files_under_the_new_name_and_goes_on() {
    let root = root("move-agent");
    let server = Server::start(&root, "127.0.0.1:0").await;
    let old = Agent::start(&server, &root.join("old")).await;

    let (home, new_home) = (root.join("users/Anna"), root.join("users/Anna Neu"));
    let (beside, data) = (root.join("users/Annabell"), root.join("data"));
    let large: Vec<u8> = (0..3_000_000_u32)
        .map(|index| (index.wrapping_mul(2_654_435_761) >> 13) as u8)
        .collect();
    write(&home.join("Größe 日本.txt"), b"content", 1_500_000_000);
    write(&home.join("deep/er/large.bin"), &large, 1_600_000_001);
    write(&home.join("empty"), b"", 1_000_000_000);
    fs::create_dir_all(home.join("hollow")).unwrap();
    write(&beside.join("a.txt"), b"not hers", 1_400_000_000);
    write(&data.join("b.txt"), b"elsewhere", 1_300_000_000);

    let sources = vec![protocol(&home), protocol(&beside), protocol(&data)];
    let job = server.job(sources, Vec::new()).await;
    server.back_up(job).await;
    let before = [&home, &beside, &data].map(|folder| things(folder));
    let from = server.app.devices.list(0).await.unwrap()[0].id;
    old.stop().await;
    // The new computer has nothing but one file, which stays as it is there.
    for folder in [&home, &beside, &data] {
        fs::remove_dir_all(folder).unwrap();
    }
    write(&data.join("b.txt"), b"was there", 1_700_000_000);

    let new = Agent::start(&server, &root.join("new")).await;
    let devices = server.app.devices.list(0).await.unwrap();
    let to = devices.iter().find(|device| device.id != from).unwrap().id;
    let request = MoveRequest {
        to_device: to,
        jobs: vec![job],
        folder: Some(MovedFolder {
            from: protocol(&home),
            to: protocol(&new_home),
        }),
        restore: true,
        request_id: "the-move-of-a-computer".into(),
    };
    // What the agent can is known with its first poll.
    let mut answer = None;
    for _ in 0..200 {
        let commands = &server.app.commands;
        let moved = commands.move_jobs(&server.app.store, from, request.clone(), now_ms());
        match moved.await {
            Ok(moved) => {
                answer = Some(moved);
                break;
            }
            Err(error) => assert!(error.to_string().contains("agent"), "{error}"),
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let answer = answer.expect("the agent never said that it can");
    server.app.changes.send_replace(());
    let result = server.answer(answer.restores[0]).await;
    let CommandResult::Restored {
        files,
        kept,
        failed,
        warnings,
        ..
    } = result
    else {
        panic!("{result:?}");
    };
    assert_eq!((files, kept, failed), (4, 1, 0), "{warnings:?}");

    assert!(!home.exists(), "nothing goes to the old name");
    assert_eq!(things(&new_home), before[0]);
    assert_eq!(things(&beside), before[1]);
    assert_eq!(fs::read(data.join("b.txt")).unwrap(), b"was there");

    // The job is on, has the new paths, and its backup holds the files that came back.
    let jobs = server.app.jobs.list().await.unwrap();
    let there = jobs.iter().find(|job| job.id == answer.jobs[0]).unwrap();
    assert!(there.settings.enabled);
    let paths = [&new_home, &beside, &data].map(|folder| protocol(folder));
    assert_eq!(there.settings.paths, paths);
    let snapshot = server.back_up(answer.jobs[0]).await;
    let backed_up = server.read_back(snapshot).await;
    let name = format!("{}/deep/er/large.bin", protocol(&new_home));
    assert_eq!(backed_up[&name].content.as_deref(), Some(&large[..]));
    new.stop().await;
    server.stop().await;
    fs::remove_dir_all(&root).unwrap();
}
