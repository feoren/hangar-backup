//! Signs the programs of a release, offline: writes `<file>.sig` beside each, which the server
//! hands out and an agent checks before it replaces itself.
//!
//!     cargo run -p hangar-backup-protocol --example sign-release -- X.Y.Z <file>...
//!     cargo run -p hangar-backup-protocol --example sign-release -- public-key
//!
//! The private key is the 32-byte seed of an Ed25519 key in hex, from `HANGAR_BACKUP_SIGNING_KEY`
//! or from the file `HANGAR_BACKUP_SIGNING_KEY_FILE` names. It is never printed and never belongs
//! on a server. `public-key` prints the other half, which the agents are built with
//! (`HANGAR_BACKUP_UPDATE_KEY`); where that is set while signing, the key has to be one of them. The files
//! are named as ADR 0004 names them.

use std::path::Path;
use std::process::ExitCode;

use aws_lc_rs::digest;
use aws_lc_rs::signature::{Ed25519KeyPair, KeyPair as _};
use hangar_backup_protocol::ease::SignedProgram;
use hangar_backup_protocol::Target;

const SEED: &str = "HANGAR_BACKUP_SIGNING_KEY";
const SEED_FILE: &str = "HANGAR_BACKUP_SIGNING_KEY_FILE";
const PUBLIC: &str = "HANGAR_BACKUP_UPDATE_KEY";

fn main() -> ExitCode {
    match run(std::env::args().skip(1).collect()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("sign-release: {error}");
            ExitCode::FAILURE
        }
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// The key pair of a seed in hex. No error names any part of it.
fn pair(seed: &str) -> Result<Ed25519KeyPair, String> {
    let wrong = || "the signing key is not 64 hex digits".to_owned();
    let seed = seed.trim().as_bytes();
    if seed.len() != 64 || !seed.iter().all(u8::is_ascii_hexdigit) {
        return Err(wrong());
    }
    let bytes: Vec<u8> = seed
        .chunks(2)
        .filter_map(|pair| u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok())
        .collect();
    Ed25519KeyPair::from_seed_unchecked(&bytes).map_err(|_| wrong())
}

fn given_pair() -> Result<Ed25519KeyPair, String> {
    if let Ok(seed) = std::env::var(SEED) {
        if !seed.is_empty() {
            return pair(&seed);
        }
    }
    let path = std::env::var_os(SEED_FILE)
        .ok_or_else(|| format!("set {SEED} or {SEED_FILE} to the signing key"))?;
    let seed = std::fs::read_to_string(&path)
        .map_err(|error| format!("the file of the signing key cannot be read: {error}"))?;
    pair(&seed)
}

fn run(arguments: Vec<String>) -> Result<(), String> {
    let Some((first, files)) = arguments.split_first() else {
        return Err("usage: sign-release X.Y.Z <file>... | sign-release public-key".into());
    };
    let pair = given_pair()?;
    let public = hex(pair.public_key().as_ref());
    if first == "public-key" {
        println!("{public}");
        return Ok(());
    }
    let built_in = std::env::var(PUBLIC).unwrap_or_default();
    if !built_in.is_empty() && !built_in.split(',').any(|key| key.trim() == public) {
        return Err(format!("the signing key does not belong to {PUBLIC}"));
    }
    if files.is_empty() {
        return Err("name the programs to sign".into());
    }
    for file in files {
        let path = Path::new(file);
        let content = std::fs::read(path).map_err(|error| format!("{file}: {error}"))?;
        let program = sign(&pair, path, first, &content)?;
        let text = serde_json::to_string(&program).map_err(|error| error.to_string())?;
        let mut signature = path.as_os_str().to_owned();
        signature.push(".sig");
        std::fs::write(&signature, text).map_err(|error| format!("{file}.sig: {error}"))?;
        println!("signed {} {first}", program.name);
    }
    Ok(())
}

/// What goes into `<file>.sig`.
fn sign(
    pair: &Ed25519KeyPair,
    path: &Path,
    version: &str,
    content: &[u8],
) -> Result<SignedProgram, String> {
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| Target::of_file(name).is_some())
        .ok_or_else(|| format!("{} is no program of a release", path.display()))?;
    let numbers: Vec<&str> = version.split('.').collect();
    let number = |part: &&str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
    if numbers.len() != 3 || !numbers.iter().all(number) {
        return Err(format!("{version} is no version X.Y.Z"));
    }
    let mut program = SignedProgram {
        name: name.to_owned(),
        version: version.to_owned(),
        size: content.len() as u64,
        sha256: hex(digest::digest(&digest::SHA256, content).as_ref()),
        signature: String::new(),
    };
    program.signature = hex(pair.sign(&program.message()).as_ref());
    match program.is_well_formed() {
        true => Ok(program),
        false => Err(format!("{name} cannot be signed: empty or too large")),
    }
}

#[cfg(test)]
mod tests {
    use aws_lc_rs::signature::{UnparsedPublicKey, ED25519};

    use super::*;

    #[test]
    fn what_is_signed_is_verified_with_the_public_half() {
        // A key of this test only.
        let pair = pair(&"07".repeat(32)).unwrap();
        let file = Path::new("out/hangar-backup-agent-linux-x86_64");
        let program = sign(&pair, file, "0.3.0", b"program").unwrap();
        assert_eq!(program.name, "hangar-backup-agent-linux-x86_64");
        let signature: Vec<u8> = (0..64)
            .map(|at| u8::from_str_radix(&program.signature[at * 2..at * 2 + 2], 16).unwrap())
            .collect();
        UnparsedPublicKey::new(&ED25519, pair.public_key().as_ref())
            .verify(&program.message(), &signature)
            .unwrap();
        assert!(sign(&pair, Path::new("notes.txt"), "0.3.0", b"x").is_err());
        assert!(sign(&pair, file, "v0.3", b"x").is_err());
        assert!(sign(&pair, file, "0.3.0", b"").is_err());
    }

    #[test]
    fn a_key_that_is_none_is_refused_without_naming_it() {
        for seed in ["", "abc", &"zz".repeat(32), &"+1".repeat(32)] {
            let error = pair(seed).err().unwrap();
            assert_eq!(error, "the signing key is not 64 hex digits");
        }
    }
}
