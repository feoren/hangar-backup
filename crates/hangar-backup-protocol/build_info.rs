//! What the build scripts of this workspace share: the build number and, for Windows programs, the
//! icon and the version resource ("Properties, Details"), which signing services ask for.
//!
//! The resources are written here as a `.res` file, which the MSVC linker (and `lld-link`) takes as it
//! is: no resource compiler and no dependency, and nothing happens for other systems.

use std::path::{Path, PathBuf};
use std::process::Command;

const BUILD: &str = "HANGAR_BACKUP_BUILD";
/// The logo in the sizes Windows asks for, drawn by `tools/program-icon.mjs`.
#[allow(dead_code)] // As below.
const ICON: &[u8] = include_bytes!("program.ico");

/// The number of commits, so it names the source a program was built from. A build without the
/// repository, as in Docker, gets the number in `HANGAR_BACKUP_BUILD`.
pub fn build_number() -> Option<u32> {
    println!("cargo:rerun-if-env-changed={BUILD}");
    // Every commit and checkout adds a line here. A path that is missing would rebuild each time.
    let log = "../.git/logs/HEAD";
    let nested = "../../.git/logs/HEAD";
    for path in [log, nested] {
        if Path::new(path).is_file() {
            println!("cargo:rerun-if-changed={path}");
        }
    }
    let given = std::env::var(BUILD).ok();
    given.and_then(number).or_else(count_commits)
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

/// Puts the icon and the version resource into the programs of this package, when they are for Windows.
/// `program` is the name of the file without `.exe`.
#[allow(dead_code)] // Not every build script that shares this file makes programs.
pub fn link_resources(program: &str, description: &str) {
    let of = |name: &str| std::env::var(name).unwrap_or_default();
    if of("CARGO_CFG_TARGET_OS") != "windows" || of("CARGO_CFG_TARGET_ENV") != "msvc" {
        return;
    }
    let part = |name: &str| of(name).parse::<u16>().unwrap_or(0);
    // A field of the number holds 16 bits; the text beside it holds the whole build number.
    let build = build_number().unwrap_or(0);
    let numbers = [
        part("CARGO_PKG_VERSION_MAJOR"),
        part("CARGO_PKG_VERSION_MINOR"),
        part("CARGO_PKG_VERSION_PATCH"),
        u16::try_from(build).unwrap_or(u16::MAX),
    ];
    let version = format!("{}.{}.{}.{build}", numbers[0], numbers[1], numbers[2]);
    let file = format!("{program}.exe");
    let strings = [
        ("CompanyName", "Feoren"),
        ("FileDescription", description),
        ("FileVersion", version.as_str()),
        ("InternalName", program),
        ("LegalCopyright", "Copyright (c) 2026 Feoren. MIT License."),
        ("OriginalFilename", file.as_str()),
        ("ProductName", "Hangar Backup"),
        ("ProductVersion", version.as_str()),
    ];
    let out = PathBuf::from(of("OUT_DIR")).join("program.res");
    if let Err(error) = std::fs::write(&out, resource_file(numbers, &strings)) {
        println!("cargo:warning=no resources: {error}");
        std::process::exit(1);
    }
    println!("cargo:rustc-link-arg-bins={}", out.display());
}

/// A `.res` file: an empty entry that marks the format, then each resource with its header.
fn resource_file(version: [u16; 4], strings: &[(&str, &str)]) -> Vec<u8> {
    const RT_ICON: u16 = 3;
    const RT_GROUP_ICON: u16 = 14;
    const RT_VERSION: u16 = 16;
    let mut file = Vec::new();
    add_resource(&mut file, 0, 0, &[]);
    let (group, pictures) = icon_group(ICON);
    for (name, picture) in (1..).zip(pictures) {
        add_resource(&mut file, RT_ICON, name, picture);
    }
    add_resource(&mut file, RT_GROUP_ICON, 1, &group);
    add_resource(&mut file, RT_VERSION, 1, &version_info(version, strings));
    file
}

fn add_resource(file: &mut Vec<u8>, kind: u16, name: u16, data: &[u8]) {
    const ENGLISH_US: u16 = 0x0409;
    let (flags, language) = if kind == 0 {
        (0, 0)
    } else {
        (0x0030u16, ENGLISH_US)
    };
    file.extend((data.len() as u32).to_le_bytes());
    file.extend(32u32.to_le_bytes());
    // Type and name as numbers, each behind the mark 0xFFFF.
    for word in [0xffff, kind, 0xffff, name] {
        file.extend(word.to_le_bytes());
    }
    file.extend(0u32.to_le_bytes());
    file.extend(flags.to_le_bytes());
    file.extend(language.to_le_bytes());
    file.extend([0; 8]);
    file.extend(data);
    align(file);
}

/// Takes an ICO file apart: the list of its pictures, as a program holds it, and the pictures. In the
/// file an entry ends with the place of its picture, in a program with the number of its resource.
fn icon_group(ico: &[u8]) -> (Vec<u8>, Vec<&[u8]>) {
    const HEAD: usize = 6;
    const ENTRY: usize = 16;
    let long =
        |at: usize| u32::from_le_bytes([ico[at], ico[at + 1], ico[at + 2], ico[at + 3]]) as usize;
    let count = u16::from_le_bytes([ico[4], ico[5]]);
    let mut group = ico[..HEAD].to_vec();
    let mut pictures = Vec::new();
    for number in 1..=count {
        let entry = HEAD + ENTRY * usize::from(number - 1);
        let (length, start) = (long(entry + 8), long(entry + 12));
        group.extend(&ico[entry..entry + 12]);
        group.extend(number.to_le_bytes());
        pictures.push(&ico[start..start + length]);
    }
    (group, pictures)
}

fn align(bytes: &mut Vec<u8>) {
    bytes.resize(bytes.len().next_multiple_of(4), 0);
}

fn wide(text: &str) -> Vec<u8> {
    let units = text.encode_utf16().chain([0]);
    units.flat_map(u16::to_le_bytes).collect()
}

/// One node of `VS_VERSIONINFO`: length, length of the value (in characters for text), whether it
/// is text, key, value, children; each of the last three starts on a multiple of 4.
fn node(key: &str, text: bool, value: &[u8], children: &[Vec<u8>]) -> Vec<u8> {
    let count = if text { value.len() / 2 } else { value.len() };
    let mut bytes = vec![0, 0];
    bytes.extend((count as u16).to_le_bytes());
    bytes.extend(u16::from(text).to_le_bytes());
    bytes.extend(wide(key));
    align(&mut bytes);
    bytes.extend(value);
    for child in children {
        align(&mut bytes);
        bytes.extend(child);
    }
    let length = bytes.len() as u16;
    bytes[..2].copy_from_slice(&length.to_le_bytes());
    bytes
}

fn version_info(version: [u16; 4], strings: &[(&str, &str)]) -> Vec<u8> {
    let [major, minor, patch, build] = version.map(u32::from);
    let (high, low) = ((major << 16) | minor, (patch << 16) | build);
    // VS_FIXEDFILEINFO: signature, its version, file and product version, flags and their mask,
    // made for Windows NT, an application, no subtype, no date.
    let fixed: Vec<u8> = [
        0xfeef_04bd,
        0x0001_0000,
        high,
        low,
        high,
        low,
        0x3f,
        0,
        0x0004_0004,
        1,
        0,
        0,
        0,
    ]
    .into_iter()
    .flat_map(u32::to_le_bytes)
    .collect();
    let strings: Vec<Vec<u8>> = strings
        .iter()
        .map(|(key, value)| node(key, true, &wide(value), &[]))
        .collect();
    // English (US), Unicode: the same in the name of the table and in `Translation`.
    let table = node("040904B0", true, &[], &strings);
    let translation = 0x04b0_0409u32.to_le_bytes();
    node(
        "VS_VERSION_INFO",
        false,
        &fixed,
        &[
            node("StringFileInfo", true, &[], &[table]),
            node(
                "VarFileInfo",
                true,
                &[],
                &[node("Translation", false, &translation, &[])],
            ),
        ],
    )
}
