//! Puts the version together as `X.Y.Z-Build`; without a build number it is only `X.Y.Z`
//! (`build_info.rs`).

mod build_info;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=build_info.rs");
    // The commit of a release writes the build number behind a "+" (ADR 0003); counted again here.
    let version = env!("CARGO_PKG_VERSION");
    let version = version.split_once('+').map_or(version, |(base, _)| base);
    let build = build_info::build_number();
    let full = build.map_or_else(|| version.to_owned(), |build| format!("{version}-{build}"));
    println!("cargo:rustc-env=HANGAR_BACKUP_VERSION={full}");
}
