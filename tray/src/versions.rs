//! What the Explorer's menu starts: `--versions <path>` opens the earlier versions of the file or
//! folder in the web interface.

use std::path::Path;

use anyhow::Context as _;
use hangar_backup_agent::{
    default_dir, platform, read_server, system, versions_address, DIR_VARIABLE,
};

use crate::desktop;
use crate::texts::Texts;

pub fn show(path: &Path) {
    if let Err(error) = open(path) {
        eprintln!("hangar-backup-tray: {error:#}");
        let language = sys_locale::get_locale().unwrap_or_default();
        desktop::tell(
            "Hangar Backup",
            Texts::for_language(&language).versions_failed,
        );
    }
}

fn open(path: &Path) -> anyhow::Result<()> {
    // The service's word counts; otherwise an agent somebody runs by hand.
    let service = system::Layout::system().ok().map(|layout| layout.status);
    let server = match service.and_then(|dir| read_server(&dir)) {
        Some(server) => server,
        None => {
            let own = default_dir(platform(), &|name| std::env::var_os(name))
                .with_context(|| format!("no folder for the agent's data; set {DIR_VARIABLE}"))?;
            read_server(&own).context("this computer is not connected to a server")?
        }
    };
    // A link is backed up as itself, so it is shown like a file.
    let folder = std::fs::symlink_metadata(path).is_ok_and(|found| found.is_dir());
    desktop::open_in_browser(&versions_address(&server, path, folder)?)?;
    Ok(())
}
