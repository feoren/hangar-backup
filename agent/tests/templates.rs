//! The ready programs as they are written into the hook folder, run by their shell against a folder
//! of the test.

mod support;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use support::TempDir;

/// An agent folder with the script in `hooks`, its empty values filled in.
fn placed(dir: &TempDir, name: &str, script: &str, fill: &[(&str, &str)]) -> PathBuf {
    let hooks = dir.path().join("hooks");
    fs::create_dir_all(&hooks).unwrap();
    let mut script = script.replace("\r\n", "\n");
    for (from, to) in fill {
        assert!(script.contains(from), "{from} is not in {name}");
        script = script.replace(from, to);
    }
    let path = hooks.join(name);
    fs::write(&path, script).unwrap();
    // Windows PowerShell does not find its own folder behind the long form of a path.
    PathBuf::from(path.to_str().unwrap().trim_start_matches(r"\\?\"))
}

/// Programs of these names, early on the `PATH`, which note that they ran.
fn planted(dir: &Path, names: &[&str]) -> PathBuf {
    let planted = dir.join("planted");
    fs::create_dir_all(&planted).unwrap();
    let ran = dir.join("ran");
    let ran = ran.to_str().unwrap().trim_start_matches(r"\\?\");
    for name in names {
        if cfg!(windows) {
            let text = format!("@echo {name}>>\"{ran}\"\r\n@exit /b 0\r\n");
            fs::write(planted.join(format!("{name}.cmd")), text).unwrap();
        } else {
            let path = planted.join(name);
            fs::write(&path, format!("#!/bin/sh\necho {name} >>'{ran}'\n")).unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt as _;
                fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
            }
        }
    }
    planted
}

/// Runs the script with the planted programs ahead of all others.
fn run_with(script: &Path, planted: &Path) -> std::process::ExitStatus {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let ahead = std::iter::once(planted.to_owned()).chain(std::env::split_paths(&path));
    let path = std::env::join_paths(ahead).unwrap();
    let mut command = match cfg!(windows) {
        true => {
            let mut command = Command::new("powershell");
            command.args([
                "-NoProfile",
                "-NonInteractive",
                "-ExecutionPolicy",
                "Bypass",
            ]);
            command.arg("-File").arg(script);
            command
        }
        false => {
            let mut command = Command::new("sh");
            command.arg(script);
            command
        }
    };
    command
        .env("PATH", path)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .unwrap()
}

/// A program on the `PATH` may be anybody's, and the script runs as the system or root.
#[cfg(windows)]
#[test]
fn no_program_is_taken_from_the_path() {
    let database = |dir: &TempDir| {
        let path = dir.path().join("app.db");
        fs::write(&path, b"x").unwrap();
        path.to_str()
            .unwrap()
            .trim_start_matches(r"\\?\")
            .to_owned()
    };
    let dir = TempDir::new("template-path-sqlite");
    let named = format!("$databases = @('{}')", database(&dir));
    let script = placed(
        &dir,
        "sqlite-before.ps1",
        include_str!("../src/templates/sqlite-before.ps1"),
        &[("$databases = @()", &named)],
    );
    let sqlite = planted(dir.path(), &["sqlite3"]);
    // 7: the program is not where it is taken from.
    assert_eq!(run_with(&script, &sqlite).code(), Some(7));
    assert!(
        !dir.path().join("ran").exists(),
        "sqlite3 from the PATH ran"
    );

    let dir = TempDir::new("template-path-docker");
    // The programs are looked for in an empty folder, whatever this computer has installed.
    // PowerShell sets `ProgramFiles` itself, so the script is changed.
    let empty = dir.path().join("programs");
    fs::create_dir_all(&empty).unwrap();
    let empty = empty.to_str().unwrap().trim_start_matches(r"\\?\");
    let elsewhere = format!("Join-Path '{empty}' $_");
    let nothing = ("Join-Path $env:ProgramFiles $_", elsewhere.as_str());
    let script = placed(
        &dir,
        "docker-before.ps1",
        include_str!("../src/templates/docker-before.ps1"),
        &[
            ("$containers = @()", "$containers = @('hb-agent-test-none')"),
            nothing,
        ],
    );
    let docker = planted(dir.path(), &["docker"]);
    assert_eq!(run_with(&script, &docker).code(), Some(7));
    fs::write(
        dir.path().join("docker-stopped.txt"),
        "hb-agent-test-none\n",
    )
    .unwrap();
    let script = placed(
        &dir,
        "docker-after.ps1",
        include_str!("../src/templates/docker-after.ps1"),
        &[nothing],
    );
    assert_eq!(run_with(&script, &docker).code(), Some(7));
    assert!(!dir.path().join("ran").exists(), "docker from the PATH ran");
}

/// Whoever may write to the folder of a database could put a link to another one there.
#[test]
fn the_sqlite_program_follows_no_link() {
    let dir = TempDir::new("template-sqlite-link");
    let real = dir.path().join("real");
    fs::create_dir_all(&real).unwrap();
    fs::write(real.join("app.db"), b"x").unwrap();
    let way = dir.path().join("way");
    let plain = |path: &Path| {
        path.to_str()
            .unwrap()
            .trim_start_matches(r"\\?\")
            .to_owned()
    };
    #[cfg(unix)]
    std::os::unix::fs::symlink(&real, &way).unwrap();
    #[cfg(windows)]
    assert!(Command::new("cmd")
        .args(["/c", "mklink", "/J", &plain(&way), &plain(&real)])
        .stdout(std::process::Stdio::null())
        .status()
        .unwrap()
        .success());
    let database = plain(&way.join("app.db"));
    let status = if cfg!(windows) {
        let named = format!("$databases = @('{database}')");
        let script = placed(
            &dir,
            "sqlite-before.ps1",
            include_str!("../src/templates/sqlite-before.ps1"),
            &[("$databases = @()", &named)],
        );
        // Never run: the link is noticed first.
        fs::write(dir.path().join("hooks/sqlite3.exe"), b"").unwrap();
        run_with(&script, &planted(dir.path(), &[]))
    } else {
        let copy = format!("copy {database}\n[ \"$number\"");
        let script = placed(
            &dir,
            "sqlite-before.sh",
            include_str!("../src/templates/sqlite-before.sh"),
            &[("[ \"$number\"", &copy)],
        );
        run_with(&script, &planted(dir.path(), &[]))
    };
    assert_eq!(status.code(), Some(4));
}

/// The name, the script and what is filled in.
#[cfg(unix)]
type Script<'a> = (&'a str, &'a str, &'a [(&'a str, &'a str)]);

#[cfg(unix)]
#[test]
fn no_program_is_taken_from_the_path() {
    let dir = TempDir::new("template-path");
    let database = dir.path().join("app.db");
    fs::write(&database, b"x").unwrap();
    let copy = format!("copy {}\n[ \"$number\"", database.display());
    let all = planted(
        dir.path(),
        &[
            "sqlite3",
            "docker",
            "pg_dumpall",
            "runuser",
            "mariadb-dump",
            "mysqldump",
        ],
    );
    let scripts: [Script; 4] = [
        (
            "sqlite-before.sh",
            include_str!("../src/templates/sqlite-before.sh"),
            &[("[ \"$number\"", &copy)],
        ),
        (
            "docker-before.sh",
            include_str!("../src/templates/docker-before.sh"),
            &[("containers=\"\"", "containers=\"hb-agent-test-none\"")],
        ),
        (
            "postgresql-before.sh",
            include_str!("../src/templates/postgresql-before.sh"),
            &[],
        ),
        (
            "mariadb-before.sh",
            include_str!("../src/templates/mariadb-before.sh"),
            &[],
        ),
    ];
    for (name, script, fill) in scripts {
        let script = placed(&dir, name, script, fill);
        // Fails or not, as the computer has the program or not.
        run_with(&script, &all);
        assert!(
            !dir.path().join("ran").exists(),
            "{name} ran one from the PATH"
        );
    }
}

#[cfg(windows)]
#[test]
fn an_export_that_cannot_be_removed_is_no_success() {
    use std::os::windows::fs::OpenOptionsExt as _;

    let dir = TempDir::new("template-leftover");
    let script = placed(
        &dir,
        "postgresql-after.ps1",
        &include_str!("../src/templates/export-after.ps1").replace("KIND", "postgresql"),
        &[],
    );
    let export = dir.path().join("export").join("postgresql");
    fs::create_dir_all(&export).unwrap();
    fs::write(export.join("all.sql"), b"rows").unwrap();
    // Held without sharing the right to delete it.
    let held = fs::OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(export.join("all.sql"))
        .unwrap();
    let nothing = planted(dir.path(), &[]);
    assert_eq!(run_with(&script, &nothing).code(), Some(1));
    drop(held);
    assert!(run_with(&script, &nothing).success());
    assert!(!export.join("all.sql").exists());
}

/// Runs the script of Linux in a container of this test's own with a real SQLite, against `dir`
/// as the agent's folder.
fn in_sqlite(dir: &TempDir, command: &str) -> bool {
    let folder = dir.path().to_str().unwrap().trim_start_matches(r"\\?\");
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let next = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let name = format!("hb-agent-test-sqlite-{}-{next}", std::process::id());
    Command::new("docker")
        .args(["run", "--rm", "--name", &name, "--user", "root"])
        .args(["-v", &format!("{folder}:/agent")])
        .args(["--entrypoint", "sh", "keinos/sqlite3:latest", "-c", command])
        .env("MSYS_NO_PATHCONV", "1")
        .status()
        .unwrap()
        .success()
}

/// A journal whose "super-journal" is another file: a database opened for writing plays it back and
/// then deletes that file.
fn forged_journal(super_journal: &str) -> Vec<u8> {
    const MAGIC: [u8; 8] = [0xd9, 0xd5, 0x05, 0xf9, 0x20, 0xa1, 0x63, 0xd7];
    let mut journal = MAGIC.to_vec();
    // No records, no nonce, two pages before, sectors of 512 and pages of 4096 bytes.
    for number in [0_u32, 0, 2, 512, 4096] {
        journal.extend(number.to_be_bytes());
    }
    journal.resize(512, 0);
    let sum = super_journal
        .bytes()
        .fold(0_u32, |sum, byte| sum.wrapping_add(byte as i8 as u32));
    journal.extend((0x4000_0000_u32 / 4096 + 1).to_be_bytes());
    journal.extend(super_journal.bytes());
    journal.extend((super_journal.len() as u32).to_be_bytes());
    journal.extend(sum.to_be_bytes());
    journal.extend(MAGIC);
    journal
}

/// The script with this database of the agent's folder, which is made with one row.
fn with_database(dir: &TempDir, name: &str) {
    let fill = format!("copy \"/agent/{name}\"\n[ \"$number\"");
    placed(
        dir,
        "sqlite-before.sh",
        include_str!("../src/templates/sqlite-before.sh"),
        &[("[ \"$number\"", &fill)],
    );
    let make = format!("sqlite3 \"/agent/{name}\" 'create table t(x); insert into t values (1);'");
    assert!(in_sqlite(dir, &make));
}

#[test]
#[ignore = "needs Docker with the image keinos/sqlite3"]
fn a_quote_in_the_name_of_a_database_does_not_break_the_copy() {
    let dir = TempDir::new("template-sqlite-quote");
    with_database(&dir, "it's.db");
    assert!(in_sqlite(&dir, "sh /agent/hooks/sqlite-before.sh"));
    let copy = dir.path().join("export/sqlite/1.db");
    assert!(copy.is_file(), "the copy is named by its number");
}

#[test]
#[ignore = "needs Docker with the image keinos/sqlite3"]
fn a_forged_journal_makes_the_sqlite_program_delete_nothing() {
    let dir = TempDir::new("template-sqlite-journal");
    with_database(&dir, "app.db");
    assert!(in_sqlite(&dir, "sh /agent/hooks/sqlite-before.sh"));
    fs::write(dir.path().join("victim"), b"precious").unwrap();
    let journal = forged_journal("/agent/victim");
    fs::write(dir.path().join("app.db-journal"), journal).unwrap();
    let done = in_sqlite(&dir, "sh /agent/hooks/sqlite-before.sh");
    assert!(
        dir.path().join("victim").is_file(),
        "it was deleted as root"
    );
    assert!(
        !done,
        "nothing is copied of a database that was not cleaned up"
    );
}

/// The script with a stand-in for Docker: it knows `here`, refuses to start `stuck`, and notes
/// what it was asked to start.
fn after_docker(dir: &TempDir, list: &str) -> (i32, String, String) {
    after_docker_with(dir, list, false)
}

/// With `full` the new list cannot be written.
fn after_docker_with(dir: &TempDir, list: &str, full: bool) -> (i32, String, String) {
    let plain = |path: PathBuf| {
        let text = path.to_str().unwrap();
        text.trim_start_matches(r"\\?\").to_owned()
    };
    let asked = plain(dir.path().join("asked"));
    let notes = dir.path().join("docker-stopped.txt");
    fs::write(&notes, list).unwrap();
    let _ = fs::remove_file(dir.path().join("asked"));
    let status = if cfg!(windows) {
        let fake = dir.path().join("fake.cmd");
        let text = format!("@if \"%1\"==\"inspect\" if \"%2\"==\"gone\" exit /b 1\r\n@if \"%1\"==\"start\" echo %2>>\"{asked}\"\r\n@if \"%1\"==\"start\" if \"%2\"==\"stuck\" exit /b 1\r\n@exit /b 0\r\n");
        fs::write(&fake, text).unwrap();
        let found = format!("$docker = '{}'", plain(fake));
        let written = r#"[IO.File]::WriteAllLines("$list.part", [string[]]$rest)"#;
        let failing = r#"[IO.File]::WriteAllText("$list.part", ''); [IO.File]::ReadAllText("$list.not\there")"#;
        let mut fill = vec![("if (-not $docker) { exit 7 }", found.as_str())];
        if full {
            fill.push((written, failing));
        }
        let script = placed(
            dir,
            "docker-after.ps1",
            include_str!("../src/templates/docker-after.ps1"),
            &fill,
        );
        run_with(&script, dir.path())
    } else {
        let fake = dir.path().join("fake.sh");
        let text = format!("#!/bin/sh\n[ \"$1\" != inspect ] || [ \"$2\" != gone ] || exit 1\n[ \"$1\" != start ] || echo \"$2\" >> '{asked}'\n[ \"$1\" != start ] || [ \"$2\" != stuck ]\n");
        fs::write(&fake, text).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            fs::set_permissions(&fake, fs::Permissions::from_mode(0o755)).unwrap();
        }
        // A `grep` that cannot write ends with 2.
        let failing = if full { "grep() { return 2; }\n" } else { "" };
        let found = format!("docker={}\n{failing}", plain(fake));
        let script = placed(
            dir,
            "docker-after.sh",
            include_str!("../src/templates/docker-after.sh"),
            &[("docker=docker\n", &found)],
        );
        run_with(&script, dir.path())
    };
    let read = |path: PathBuf| {
        let text = fs::read_to_string(path).unwrap_or_default();
        text.split_whitespace().collect::<Vec<_>>().join(" ")
    };
    (
        status.code().unwrap(),
        read(dir.path().join("asked")),
        read(notes),
    )
}

#[test]
fn a_container_that_is_gone_or_stuck_holds_up_no_other() {
    let dir = TempDir::new("template-docker-after");
    let (code, asked, left) = after_docker(&dir, "a\ngone\nstuck\nz\n");
    assert_ne!(code, 0);
    assert_eq!(asked, "a stuck z");
    // What was started is not started again, and what is gone is forgotten.
    assert_eq!(left, "stuck");
    let (code, _, left) = after_docker(&dir, "gone\n");
    assert_eq!((code, left.as_str()), (8, ""), "told once");
}

#[cfg(windows)]
#[test]
fn the_newest_mariadb_is_taken() {
    let dir = TempDir::new("template-newest");
    let programs = dir.path().join("programs");
    for (folder, name) in [
        ("MariaDB 10.6", "mariadb-dump.exe"),
        ("MariaDB 11.4", "mariadb-dump.exe"),
        ("MariaDB 9.1", "mariadb-dump.exe"),
    ] {
        fs::create_dir_all(programs.join(folder).join("bin")).unwrap();
        fs::write(programs.join(folder).join("bin").join(name), b"").unwrap();
    }
    let chosen = dir.path().join("chosen");
    let chosen = chosen.to_str().unwrap().trim_start_matches(r"\\?\");
    let tell = format!("$dump.FullName | Set-Content '{chosen}'; exit 0");
    let found = format!(
        "\"{}\\$_\"",
        programs.to_str().unwrap().trim_start_matches(r"\\?\")
    );
    let script = placed(
        &dir,
        "mariadb-before.ps1",
        include_str!("../src/templates/mariadb-before.ps1"),
        &[
            ("\"$env:ProgramFiles\\$_\"", &found),
            ("& $dump.FullName $options", &tell),
        ],
    );
    assert!(run_with(&script, dir.path()).success());
    let chosen = fs::read_to_string(dir.path().join("chosen")).unwrap();
    assert!(chosen.contains("MariaDB 11.4"), "{chosen}");
}

/// The list of what is stopped must not be lost over a disk that is full.
#[test]
fn a_list_that_cannot_be_written_stays_as_it_was() {
    let dir = TempDir::new("template-docker-full");
    let (code, asked, left) = after_docker_with(&dir, "a\nz\n", true);
    assert_eq!((code, left.as_str()), (6, "a z"));
    assert_eq!(asked, "a z", "it holds up no other");
    let (code, _, left) = after_docker(&dir, "a\nz\n");
    assert_eq!((code, left.as_str()), (0, ""));
}
