//! Puts the version together as `X.Y.Z-Build`. The build number is the number of commits, so it
//! names the source a program was built from. A build without the repository, as in Docker, gets
//! the number in `HANGAR_BACKUP_BUILD`. Without either, the version is only `X.Y.Z`.

use std::path::Path;
use std::process::Command;

const BUILD: &str = "HANGAR_BACKUP_BUILD";

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed={BUILD}");
    // Every commit and checkout adds a line here. A path that is missing would rebuild each time.
    let log = "../../.git/logs/HEAD";
    if Path::new(log).exists() {
        println!("cargo:rerun-if-changed={log}");
    }
    let version = env!("CARGO_PKG_VERSION");
    let given = std::env::var(BUILD).ok();
    let build = given.and_then(number).or_else(count_commits);
    let full = build.map_or_else(|| version.to_owned(), |build| format!("{version}-{build}"));
    println!("cargo:rustc-env=HANGAR_BACKUP_VERSION={full}");
}

fn count_commits() -> Option<u32> {
    let git = |args: &[&str]| {
        let output = Command::new("git").args(args).output().ok()?;
        let text = String::from_utf8(output.stdout).ok()?;
        output.status.success().then(|| text.trim().to_owned())
    };
    // A shallow copy would count too few.
    (git(&["rev-parse", "--is-shallow-repository"])? == "false").then_some(())?;
    number(git(&["rev-list", "--count", "HEAD"])?)
}

fn number(text: String) -> Option<u32> {
    text.trim().parse().ok()
}
