//! What the Explorer's menu starts: `--versions <file>` opens the earlier versions of the file in
//! the web interface.

use std::path::Path;

use anyhow::Context as _;
use hangar_backup_agent::{
    default_dir, platform, read_server, system, versions_address, DIR_VARIABLE,
};

use crate::desktop;
use crate::texts::Texts;

pub fn show(file: &Path) {
    if let Err(error) = open(file) {
        eprintln!("hangar-backup-tray: {error:#}");
        let language = sys_locale::get_locale().unwrap_or_default();
        desktop::tell(
            "Hangar Backup",
            Texts::for_language(&language).versions_failed,
        );
    }
}

fn open(file: &Path) -> anyhow::Result<()> {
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
    desktop::open_in_browser(&versions_address(&server, file)?)?;
    Ok(())
}
