//! `web/src/wire.ts` is made from the types of this crate, so that the web interface cannot fall
//! behind them unnoticed. This test makes the file anew and compares. After a change of a type:
//!
//! ```sh
//! HANGAR_BACKUP_WRITE_WIRE=1 cargo test -p hangar-backup-protocol --test web_types
//! ```
//!
//! It reads the sources with `syn`, so nothing of it is in the library: no feature, no derive.

mod typescript;

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use hangar_backup_protocol::{agent, disk, ease, people, watch, Target};

use typescript::Module;

/// Everything in these is spoken with the web interface.
const MODULES: [&str; 8] = [
    "admin", "people", "watch", "ease", "share", "measure", "passkey", "upkeep",
];
/// But not these: what a webhook gets, and what the server says to an agent about its update.
const NOT_FOR_THE_WEB: [&str; 2] = ["WebhookNotice", "SignedProgram"];
/// What it uses of the other modules, beside what the types above lead to.
const ALSO: [&str; 6] = [
    "DiskList",
    "ImageEntries",
    "ImagePartitions",
    "JobSettings",
    "RescueCode",
    "RescueCodeRequest",
];

const HEAD: &str = "\
// Made from the types in crates/hangar-backup-protocol. Do not change it by hand:
// HANGAR_BACKUP_WRITE_WIRE=1 cargo test -p hangar-backup-protocol --test web_types
//
// Names and shapes are those of the JSON; what they mean stands there. A type is what the server
// sends; one whose name ends in `Request`, or that the server only reads, is what it takes. Every
// number is a `number`: beyond 2^53, as in `modified_ns`, it is rounded.
";

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).to_owned()
}

fn modules() -> Vec<Module> {
    let folder = root().join("src");
    let mut names: Vec<String> = std::fs::read_dir(&folder)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter_map(|name| name.strip_suffix(".rs").map(str::to_owned))
        .collect();
    names.sort();
    let read = |name: String| {
        let source = std::fs::read_to_string(folder.join(format!("{name}.rs"))).unwrap();
        Module::read(name, &source)
    };
    names.into_iter().map(read).collect()
}

/// Bounds the web interface keeps to, so that it does not repeat them.
fn bounds() -> String {
    let mut out = String::new();
    let numbers = [
        ("MAX_CHANNELS", watch::MAX_CHANNELS),
        ("MAX_DELETE", watch::MAX_DELETE),
        ("MAX_KEEP_CHARS", watch::MAX_KEEP_CHARS),
        ("MAX_LOCK_DAYS", people::MAX_LOCK_DAYS.into()),
        ("MAX_MEMBER_NAME_CHARS", people::MAX_MEMBER_NAME_CHARS),
        ("MAX_RESTORE_PATHS", agent::MAX_RESTORE_PATHS),
        (
            "MAX_SEARCH_CHARS",
            hangar_backup_protocol::admin::MAX_SEARCH_CHARS,
        ),
    ];
    for (name, value) in numbers {
        writeln!(out, "export const {name} = {value};").unwrap();
    }
    writeln!(out, "export const SECRET_KEPT = {:?};", watch::SECRET_KEPT).unwrap();
    out
}

/// `Target` writes itself as one word.
fn targets() -> String {
    let all: Vec<String> = Target::ALL.iter().map(ToString::to_string).collect();
    typescript::choice("Target", &all)
}

#[test]
fn the_web_interface_has_the_types_of_this_crate() {
    let types = typescript::render(&modules(), &MODULES, &ALSO, &NOT_FOR_THE_WEB, &["Target"]);
    let made = format!("{HEAD}\n{}\n{}\n{types}", bounds(), targets());
    let path = root().join("../../web/src/wire.ts");
    if std::env::var_os("HANGAR_BACKUP_WRITE_WIRE").is_some() {
        std::fs::write(&path, &made).unwrap();
        return;
    }
    let there = std::fs::read_to_string(&path).unwrap_or_default();
    let there = there.replace("\r\n", "\n");
    let differs = made
        .lines()
        .zip(there.lines())
        .find(|(made, there)| made != there);
    assert!(
        made == there,
        "web/src/wire.ts does not fit the types of this crate. First difference (here, there): \
         {differs:?}. Make it anew: HANGAR_BACKUP_WRITE_WIRE=1 cargo test -p \
         hangar-backup-protocol --test web_types"
    );
}

/// What the generator says about a shape is what `serde_json` makes of it.
#[test]
fn the_shapes_are_those_of_serde() {
    use serde_json::json;
    let types = typescript::render(&modules(), &MODULES, &ALSO, &NOT_FOR_THE_WEB, &["Target"]);
    let says = |text: &str| assert!(types.contains(text), "not there: {text}\n{types}");

    let pause = ease::Pause {
        since_ms: 1,
        until_ms: None,
        by: ease::PausedBy::Device,
    };
    let sent = serde_json::to_value(pause).unwrap();
    assert_eq!(
        sent,
        json!({ "since_ms": 1, "until_ms": null, "by": "device" })
    );
    says("export interface Pause {\n  since_ms: number;\n  until_ms: number | null;\n  by: PausedBy;\n}");
    says("export const PausedBy = [\"admin\", \"device\"] as const;");

    let entry = disk::ImageEntry {
        name: "a".into(),
        kind: disk::ImageEntryKind::File,
        size: Some(1),
        modified_ms: None,
        unreadable: None,
    };
    let sent = serde_json::to_value(entry).unwrap();
    assert!(sent.get("unreadable").is_none() && sent["modified_ms"].is_null());
    says("  modified_ms: number | null;\n  unreadable?: ImageUnreadable;\n");

    let failed = ease::UpdateOrder::Failed {
        at_ms: 1,
        reason: None,
    };
    let sent = serde_json::to_value([failed, ease::UpdateOrder::Waiting]).unwrap();
    assert_eq!(
        sent,
        json!([{ "state": "failed", "at_ms": 1, "reason": null }, { "state": "waiting" }])
    );
    says(
        "export type UpdateOrder =\n  | { state: \"waiting\" }\n  \
         | { state: \"failed\"; at_ms: number; reason: Reason | null };",
    );
}
