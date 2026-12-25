//! What a ZIP of the server holds, as a foreign program sees it.

use std::path::Path;
use std::process::Command;

use serde_json::Value;

use super::Answer;

/// Opens the archive with Python, which checks every check value, unpacks it and tells what is
/// there.
const READER: &str = r#"
import hashlib, json, os, struct, sys, zipfile
told = []
with zipfile.ZipFile(sys.argv[1]) as archive:
    for item in archive.infolist():
        stamp, extra = None, item.extra
        while len(extra) >= 4:
            kind, size = struct.unpack("<HH", extra[:4])
            if kind == 0x5455:
                stamp = struct.unpack("<i", extra[5:9])[0]
            extra = extra[4 + size:]
        digest = hashlib.sha256()
        with archive.open(item) as content:
            while piece := content.read(1 << 20):
                digest.update(piece)
        told.append({
            "name": item.filename, "size": item.file_size, "sha256": digest.hexdigest(),
            "local": list(item.date_time), "utc": stamp, "mode": item.external_attr >> 16,
        })
    if len(sys.argv) > 2:
        archive.extractall(sys.argv[2])
json.dump(told, sys.stdout)
"#;

pub fn read(archive: &Path, unpack: Option<&Path>) -> Vec<Value> {
    let script = archive.with_extension("py");
    std::fs::write(&script, READER).unwrap();
    let mut python = match cfg!(windows) {
        true => {
            let mut python = Command::new("py");
            python.arg("-3");
            python
        }
        false => Command::new("python3"),
    };
    python.args(["-I", "-X", "utf8"]).arg(script).arg(archive);
    if let Some(folder) = unpack {
        python.arg(folder);
    }
    let told = python.output().expect("Python 3 reads the archive");
    assert!(
        told.status.success(),
        "{}",
        String::from_utf8_lossy(&told.stderr)
    );
    serde_json::from_slice(&told.stdout).unwrap()
}

/// The body without the lengths HTTP puts in, and whether its end came.
pub fn joined(answer: &Answer) -> (Vec<u8>, bool) {
    assert_eq!(answer.header("transfer-encoding"), Some("chunked"));
    assert_eq!(answer.header("content-length"), None);
    let (mut rest, mut body) = (&answer.bytes[..], Vec::new());
    while let Some(end) = rest.windows(2).position(|pair| pair == b"\r\n") {
        let len = std::str::from_utf8(&rest[..end]).unwrap();
        let len = usize::from_str_radix(len, 16).unwrap();
        if len == 0 {
            return (body, true);
        }
        let begin = end + 2;
        let Some(piece) = rest.get(begin..begin + len) else {
            break;
        };
        body.extend(piece);
        rest = rest.get(begin + len + 2..).unwrap_or_default();
    }
    (body, false)
}
