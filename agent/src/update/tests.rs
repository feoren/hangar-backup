use aws_lc_rs::signature::{Ed25519KeyPair, KeyPair as _};

use super::*;
use crate::testutil::TempDir;

const FILE: &str = "hangar-backup-agent-linux-x86_64";

/// A key that exists in these tests only.
fn pair(seed: u8) -> Ed25519KeyPair {
    Ed25519KeyPair::from_seed_unchecked(&[seed; 32]).unwrap()
}

fn key(seed: u8) -> Key {
    pair(seed).public_key().as_ref().try_into().unwrap()
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn manifest(seed: u8, name: &str, version: &str, content: &[u8]) -> SignedProgram {
    let mut program = SignedProgram {
        name: name.to_owned(),
        version: version.to_owned(),
        size: content.len() as u64,
        sha256: hex(digest::digest(&digest::SHA256, content).as_ref()),
        signature: String::new(),
    };
    program.signature = hex(pair(seed).sign(&program.message()).as_ref());
    program
}

fn text(program: &SignedProgram) -> Vec<u8> {
    serde_json::to_vec(program).unwrap()
}

fn unsigned(result: Result<SignedProgram, Refused>) -> bool {
    matches!(result, Err(Refused::Unsigned(_)))
}

#[test]
fn a_signature_file_of_the_release_key_is_taken() {
    let program = manifest(1, FILE, "0.3.0", b"new program");
    let found = signed(&text(&program), &[key(1)], FILE, "0.3.0").unwrap();
    assert_eq!(found, program);
    assert_eq!(check_content(b"new program", &found), Ok(()));
    // The spare key counts like the first; an agent without a key takes nothing.
    assert!(signed(&text(&program), &[key(2), key(1)], FILE, "0.3.0").is_ok());
    assert!(unsigned(signed(&text(&program), &[], FILE, "0.3.0")));
}

#[test]
fn the_built_in_keys_are_read_one_by_one() {
    let (first, spare) = ("01".repeat(32), "ff".repeat(32));
    assert_eq!(read_keys(&format!("{first},{spare}")), [[1; 32], [255; 32]]);
    assert_eq!(read_keys(&first), [[1; 32]]);
    assert!(read_keys("").is_empty());
}

#[test]
fn every_forgery_is_refused() {
    let good = manifest(1, FILE, "0.3.0", b"new program");
    let check = |program: &SignedProgram| signed(&text(program), &[key(1)], FILE, "0.3.0");
    // Another key.
    assert!(unsigned(check(&manifest(2, FILE, "0.3.0", b"new program"))));
    // A changed part, the signature of another.
    let mut changed = manifest(1, FILE, "0.2.0", b"new program");
    changed.version = "0.3.0".into();
    assert!(unsigned(check(&changed)));
    let mut changed = good.clone();
    changed.size += 1;
    assert!(unsigned(check(&changed)));
    let mut changed = good.clone();
    changed.sha256 = "0".repeat(64);
    assert!(unsigned(check(&changed)));
    // Signed well, for another system or version.
    let other = "hangar-backup-agent-windows-x86_64.exe";
    assert!(unsigned(check(&manifest(
        1,
        other,
        "0.3.0",
        b"new program"
    ))));
    assert!(unsigned(check(&manifest(1, FILE, "0.4.0", b"new program"))));
    // No signature file at all, a cut one, one with more in it.
    let whole = text(&good);
    for broken in [&b""[..], b"<html>", &whole[..whole.len() - 1]] {
        assert!(unsigned(signed(broken, &[key(1)], FILE, "0.3.0")));
    }
    let more = String::from_utf8(whole)
        .unwrap()
        .replacen('{', "{\"x\":1,", 1);
    assert!(unsigned(signed(more.as_bytes(), &[key(1)], FILE, "0.3.0")));
    // A swapped or cut or longer program.
    for content in [&b"new progran"[..], b"new progra", b"new program."] {
        assert!(matches!(
            check_content(content, &good),
            Err(Refused::Unsigned(_))
        ));
    }
}

#[test]
fn only_a_newer_version_counts() {
    assert_eq!(newer("0.3.0", "0.2.9-41"), Ok(()));
    assert_eq!(newer("0.10.0", "0.9.0"), Ok(()));
    assert_eq!(newer("1.0.0", "0.99.99"), Ok(()));
    for wanted in ["0.2.0", "0.1.9", "0.2", "0.3.0-1", "0.3.0.1", "+1.0.0", ""] {
        assert!(newer(wanted, "0.2.0-7").is_err(), "{wanted}");
    }
}

struct Installed {
    _dir: TempDir,
    release: Release,
}

fn installed(name: &str) -> Installed {
    let dir = TempDir::new(name);
    let (program, data) = (dir.path().join("agent"), dir.path().join("data"));
    fs::create_dir_all(&data).unwrap();
    fs::write(&program, "old").unwrap();
    let release = Release {
        keys: vec![key(1)],
        target: "linux-x86_64".parse().unwrap(),
        program,
        tray: None,
        data,
    };
    Installed { _dir: dir, release }
}

impl Installed {
    fn program(&self) -> String {
        fs::read_to_string(&self.release.program).unwrap()
    }

    /// Changes to "new" as version 0.3.0; breaks off after `stop`, like a power cut that leaves
    /// everything as it is.
    fn cut_after(&self, stop: Step) {
        let release = &self.release;
        let new = beside(&release.program, "new");
        save_program(b"new", &new).unwrap();
        if stop == Step::Written || stop == Step::Tested {
            return;
        }
        let record = Record {
            command: 7,
            version: "0.3.0".into(),
            phase: Phase::Trial,
            starts: 0,
        };
        save(&release.data, &record).unwrap();
        if stop == Step::Noted {
            return;
        }
        second_name(&release.program, &beside(&release.program, "old")).unwrap();
        if stop == Step::Kept {
            return;
        }
        fs::rename(new, &release.program).unwrap();
    }

    fn swap(&self, stop: Option<Step>) -> Result<(), Refused> {
        swap(
            &self.release,
            7,
            "0.3.0",
            b"new",
            |_| Ok(()),
            |step| match Some(step) == stop {
                true => Err(io::Error::other("cut")),
                false => Ok(()),
            },
        )
    }

    fn start(&self, own: &str) -> Start {
        on_start(&self.release.data, &self.release.program, own)
    }

    fn answer(&self, own: &str) -> Option<String> {
        match answer(&self.release.data, 7, "0.3.0", own)? {
            CommandResult::Done => Some("done".into()),
            CommandResult::Failed { reason, .. } => Some(reason.unwrap().code),
            other => panic!("{other:?}"),
        }
    }
}

#[test]
fn the_new_program_takes_the_place_and_the_old_one_stays_until_confirmed() {
    let installed = installed("update-swap");
    installed.swap(None).unwrap();
    let program = &installed.release.program;
    assert_eq!(installed.program(), "new");
    assert_eq!(fs::read_to_string(beside(program, "old")).unwrap(), "old");
    assert_eq!(installed.start("0.3.0-5"), Start::Go);
    assert!(on_trial(&installed.release.data, "0.3.0-5"));
    assert!(confirm(&installed.release.data, program, "0.3.0-5"));
    assert!(!beside(program, "old").exists());
    // The answer survives the restart and needs no note.
    assert_eq!(installed.answer("0.3.0-5").as_deref(), Some("done"));
    assert_eq!(installed.start("0.3.0-5"), Start::Go);
    assert!(!confirm(&installed.release.data, program, "0.3.0-5"));
}

#[test]
fn a_failed_step_changes_nothing() {
    for stop in [Step::Written, Step::Tested, Step::Noted, Step::Kept] {
        let installed = installed("update-fail");
        assert!(installed.swap(Some(stop)).is_err(), "{stop:?}");
        assert_eq!(installed.program(), "old", "{stop:?}");
        assert!(load(&installed.release.data).is_none(), "{stop:?}");
        assert!(!beside(&installed.release.program, "new").exists());
    }
    // A new program that fails its test never gets the place.
    let installed = installed("update-test");
    let refused = swap(
        &installed.release,
        7,
        "0.3.0",
        b"new",
        |_| Err("no server".into()),
        |_| Ok(()),
    );
    assert_eq!(refused, Err(Refused::Failed("no server".into())));
    assert_eq!(installed.program(), "old");
}

#[test]
fn a_power_cut_at_any_step_leaves_an_agent_that_runs() {
    for stop in [Step::Written, Step::Tested, Step::Noted, Step::Kept] {
        let installed = installed("update-cut-early");
        installed.cut_after(stop);
        assert_eq!(installed.program(), "old", "{stop:?}");
        assert_eq!(installed.start("0.2.0"), Start::Go, "{stop:?}");
        let noted = !matches!(stop, Step::Written | Step::Tested);
        let expected = noted.then(|| reason::UPDATE_FAILED.to_owned());
        assert_eq!(installed.answer("0.2.0"), expected, "{stop:?}");
    }
    let installed = installed("update-cut-late");
    installed.cut_after(Step::Placed);
    assert_eq!(installed.program(), "new");
    assert_eq!(installed.start("0.3.0"), Start::Go);
}

#[test]
fn a_new_program_that_keeps_failing_gives_way_to_the_old_one() {
    let installed = installed("update-back");
    installed.swap(None).unwrap();
    for _ in 0..MAX_STARTS {
        assert_eq!(installed.start("0.3.0"), Start::Go);
    }
    assert_eq!(installed.start("0.3.0"), Start::Restart);
    assert_eq!(installed.program(), "old");
    assert_eq!(installed.start("0.2.0"), Start::Go);
    assert_eq!(
        installed.answer("0.2.0").as_deref(),
        Some(reason::UPDATE_TAKEN_BACK)
    );
    answered(&installed.release.data, 7);
    assert_eq!(installed.answer("0.2.0"), None, "told once");
    assert_eq!(installed.start("0.2.0"), Start::Go);
    assert_eq!(installed.program(), "old", "and not back and forth");
}

#[test]
fn a_power_cut_while_going_back_is_finished_at_the_next_start() {
    let installed = installed("update-back-cut");
    installed.swap(None).unwrap();
    let (data, program) = (&installed.release.data, &installed.release.program);
    let mut record = load(data).unwrap();
    record.phase = Phase::TakenBack;
    save(data, &record).unwrap();
    second_name(program, &beside(program, "new")).unwrap();
    assert_eq!(installed.program(), "new");
    assert_eq!(installed.start("0.3.0"), Start::Restart);
    assert_eq!(installed.program(), "old");
}

#[test]
fn without_the_program_before_the_new_one_stays() {
    let installed = installed("update-no-old");
    installed.swap(None).unwrap();
    fs::remove_file(beside(&installed.release.program, "old")).unwrap();
    let back = take_back(&installed.release.data, &installed.release.program);
    assert_eq!(back, Start::Go);
    assert_eq!(installed.program(), "new");
}

/// Windows replaces no name of a program that runs unless it has a second one.
#[test]
fn a_program_that_runs_is_replaced_and_brought_back() {
    let installed = installed("update-running");
    let release = &installed.release;
    let own = std::env::current_exe().unwrap();
    fs::remove_file(&release.program).unwrap();
    fs::copy(&own, &release.program).unwrap();
    let run = || {
        let mut command = std::process::Command::new(&release.program);
        command
            .args(["--list", "--exact", "none"])
            .stdout(std::process::Stdio::null());
        start(&mut command).unwrap()
    };
    let mut running = run();
    let content = fs::read(&own).unwrap();
    swap(release, 7, "0.3.0", &content, |_| Ok(()), |_| Ok(())).unwrap();
    let mut second = run();
    assert_eq!(take_back(&release.data, &release.program), Start::Restart);
    running.wait().unwrap();
    second.wait().unwrap();
}

/// Answers `/downloads/<FILE>.sig` with `signature` and `/downloads/<FILE>` with `program`.
async fn serve(signature: Vec<u8>, program: Vec<u8>) -> Api {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let mut request = [0; 4096];
            let read = stream.read(&mut request).await.unwrap_or(0);
            let wanted = String::from_utf8_lossy(&request[..read]).into_owned();
            let body = match wanted.starts_with(&format!("GET /downloads/{FILE}.sig ")) {
                true => &signature,
                false => &program,
            };
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = stream.write_all(head.as_bytes()).await;
            let _ = stream.write_all(body).await;
        }
    });
    Api::new(&address, None, None, crate::Timing::default()).unwrap()
}

#[tokio::test]
async fn only_the_signed_program_is_fetched() {
    let good = text(&manifest(1, FILE, "0.3.0", b"new program"));
    let fetched = |signature: &[u8], program: &[u8]| {
        let (signature, program) = (signature.to_vec(), program.to_vec());
        async move {
            let api = serve(signature, program).await;
            fetch(&api, &[key(1)], FILE, "0.3.0").await
        }
    };
    assert_eq!(
        fetched(&good, b"new program").await,
        Ok(b"new program".to_vec())
    );
    // Cut off, swapped, longer than signed.
    for content in [&b"new prog"[..], b"new progran"] {
        assert!(matches!(
            fetched(&good, content).await,
            Err(Refused::Unsigned(_))
        ));
    }
    assert!(matches!(
        fetched(&good, b"new program and more").await,
        Err(Refused::Failed(_))
    ));
    // A signature file beyond any that could be one is not read to its end.
    let mut long = good.clone();
    long.resize(MAX_SIGNATURE_FILE + 1, b' ');
    assert!(matches!(
        fetched(&long, b"new program").await,
        Err(Refused::Failed(_))
    ));
}

#[test]
fn the_test_of_a_new_program_runs_it_under_its_waiting_name() {
    let installed = installed("update-probe");
    let new = beside(&installed.release.program.with_extension("exe"), "new");
    fs::copy(std::env::current_exe().unwrap(), &new).unwrap();
    // This test program takes the arguments for filters that match nothing and ends well.
    assert_eq!(probe(&new, "0.3.0", &installed.release.data), Ok(()));
    fs::write(&new, "no program").unwrap();
    assert!(probe(&new, "0.3.0", &installed.release.data).is_err());
}
