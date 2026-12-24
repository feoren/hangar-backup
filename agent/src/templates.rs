//! Ready programs for before and after a backup (ADR 0007): databases and containers. They are
//! written into the hook folder, never over a file that is there, and hold no password. What they
//! export goes into `export/<kind>` of the agent's folder, which the job backs up and the program
//! after empties.

use std::io;
use std::path::{Path, PathBuf};
use std::str::FromStr;

use crate::access::{folder_weakness, make_folder, write_secret, Access, AccessError};
use crate::hooks;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Template {
    Postgresql,
    Mariadb,
    Sqlite,
    Docker,
}

impl FromStr for Template {
    type Err = ();

    fn from_str(text: &str) -> Result<Self, ()> {
        match text {
            "postgresql" => Ok(Self::Postgresql),
            "mariadb" => Ok(Self::Mariadb),
            "sqlite" => Ok(Self::Sqlite),
            "docker" => Ok(Self::Docker),
            _ => Err(()),
        }
    }
}

macro_rules! script {
    ($name:literal) => {{
        #[cfg(windows)]
        let script = include_str!(concat!("templates/", $name, ".ps1"));
        #[cfg(not(windows))]
        let script = include_str!(concat!("templates/", $name, ".sh"));
        script
    }};
}

impl Template {
    fn name(self) -> &'static str {
        match self {
            Self::Postgresql => "postgresql",
            Self::Mariadb => "mariadb",
            Self::Sqlite => "sqlite",
            Self::Docker => "docker",
        }
    }

    /// The program before and the one after.
    fn scripts(self) -> [&'static str; 2] {
        match self {
            Self::Postgresql => [script!("postgresql-before"), script!("export-after")],
            Self::Mariadb => [script!("mariadb-before"), script!("export-after")],
            Self::Sqlite => [script!("sqlite-before"), script!("export-after")],
            Self::Docker => [script!("docker-before"), script!("docker-after")],
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum TemplateError {
    #[error("{0} is there already and is not written over")]
    Exists(PathBuf),
    /// What is written runs with the rights of the agent.
    #[error("the folder of the agent is not safe: {0}")]
    Folder(#[from] AccessError),
    #[error("{0}: {1}")]
    Io(PathBuf, io::Error),
}

/// What was written, and the folder the job has to back up, for the ones that export.
#[derive(Debug)]
pub struct Written {
    pub before: PathBuf,
    pub after: PathBuf,
    pub export: Option<PathBuf>,
}

/// Writes the two programs of the kind into the hook folder of the agent in `dir`.
pub fn write(dir: &Path, template: Template) -> Result<Written, TemplateError> {
    let folder = dir.join(hooks::FOLDER);
    let at = |path: &Path| {
        let path = path.to_owned();
        move |error| TemplateError::Io(path, error)
    };
    Access::prepare(dir)?;
    make_folder(&folder).map_err(at(&folder))?;
    if let Some(weakness) = folder_weakness(&folder).map_err(at(&folder))? {
        return Err(AccessError::Unprotected(weakness).into());
    }
    let extension = if cfg!(windows) { "ps1" } else { "sh" };
    let paths = ["before", "after"]
        .map(|when| folder.join(format!("{}-{when}.{extension}", template.name())));
    // Both or none: half a pair would stop a container and never start it.
    if let Some(there) = paths.iter().find(|path| path.symlink_metadata().is_ok()) {
        return Err(TemplateError::Exists(there.clone()));
    }
    for (path, script) in paths.iter().zip(template.scripts()) {
        let script = script.replace("KIND", template.name());
        create(path, &script).map_err(at(path))?;
    }
    let export = match template {
        Template::Docker => None,
        _ => {
            let export = dir.join("export").join(template.name());
            make_folder(&export).map_err(at(&export))?;
            Some(export)
        }
    };
    let [before, after] = paths;
    Ok(Written {
        before,
        after,
        export,
    })
}

/// Owned as the access file is, so the service trusts what an administrator wrote.
fn create(path: &Path, script: &str) -> io::Result<()> {
    let script = script.replace("\r\n", "\n");
    // Windows PowerShell reads a file without this mark in the local code page.
    let script = match cfg!(windows) {
        true => format!("\u{feff}{}", script.replace('\n', "\r\n")),
        false => script,
    };
    write_secret(path, script.as_bytes())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TempDir;
    use std::fs;

    const ALL: [Template; 4] = [
        Template::Postgresql,
        Template::Mariadb,
        Template::Sqlite,
        Template::Docker,
    ];

    #[test]
    fn a_pair_is_written_once_and_never_over_a_file() {
        let dir = TempDir::new("templates");
        // Below the test folders everybody may write, and nothing is written into such a folder.
        #[cfg(windows)]
        {
            let user = std::env::var("USERNAME").unwrap();
            let closed = std::process::Command::new("icacls")
                .arg(dir.path())
                .args(["/inheritance:r", "/grant:r", "*S-1-5-18:(OI)(CI)F"])
                .args(["*S-1-5-32-544:(OI)(CI)F", &format!("{user}:(OI)(CI)F")])
                .output()
                .unwrap();
            assert!(closed.status.success());
        }
        for template in ALL {
            assert_eq!(template.name().parse(), Ok(template));
            let written = write(dir.path(), template).unwrap();
            assert!(written.before.is_file() && written.after.is_file());
            assert_eq!(written.export.is_none(), template == Template::Docker);
            let before = fs::read_to_string(&written.before).unwrap();
            assert!(!before.contains("KIND"));
            fs::write(&written.before, "mine").unwrap();
            fs::remove_file(&written.after).unwrap();
            let again = write(dir.path(), template);
            assert!(matches!(again, Err(TemplateError::Exists(_))));
            assert_eq!(fs::read_to_string(&written.before).unwrap(), "mine");
            assert!(!written.after.exists(), "half a pair is not written");
        }
        assert!("oracle".parse::<Template>().is_err());
    }

    /// What is written runs as the system: not into a folder that somebody else can change.
    #[test]
    fn nothing_is_written_into_a_folder_others_can_change() {
        let dir = TempDir::new("templates-open");
        let open = dir.path().join("open");
        fs::create_dir(&open).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            fs::set_permissions(&open, fs::Permissions::from_mode(0o777)).unwrap();
        }
        #[cfg(windows)]
        {
            let granted = std::process::Command::new("icacls")
                .arg(&open)
                .args(["/grant", "*S-1-5-11:(OI)(CI)M"])
                .output()
                .unwrap();
            assert!(granted.status.success());
        }
        assert!(write(&open, Template::Docker).is_err());
        assert!(!open.join("hooks").join("docker-before.ps1").exists());
        assert!(!open.join("hooks").join("docker-before.sh").exists());
    }

    #[test]
    fn no_template_holds_a_password() {
        for script in ALL.iter().flat_map(|template| template.scripts()) {
            let script = script.to_lowercase();
            assert!(!script.contains("password=") && !script.contains("pgpassword"));
        }
    }
}
