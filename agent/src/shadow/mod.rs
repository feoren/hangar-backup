//! Files that another program holds open and does not share can only be read from a copy of the
//! volume as it was at one moment: a shadow copy of the Volume Shadow Copy Service, Windows only.
//!
//! The walk asks for one the first time it meets such a file, so a run without any makes none. It is
//! made once per run for the volumes of the job's paths and released when the run ends. Where there
//! is none (no administrator rights, no service, a volume that cannot have one), the file is
//! skipped with a warning that says why, never left out silently.

#[cfg(windows)]
mod windows;

#[cfg(windows)]
pub use windows::{Shadow, Snapshot};

#[cfg(not(windows))]
pub use other::Shadow;

#[cfg(not(windows))]
mod other {
    use std::path::Path;

    use crate::read::Open;
    use crate::within::Within;

    /// Never asked for: only Windows has files that are locked this way.
    pub struct Shadow;

    impl Shadow {
        pub fn new(_roots: &[String]) -> Self {
            Self
        }

        pub fn opener(
            &mut self,
            _within: &Within,
            _path: &Path,
            _halted: &dyn Fn() -> bool,
        ) -> Result<Box<dyn Open + '_>, String> {
            Err("shadow copies exist on Windows only".to_owned())
        }
    }
}
