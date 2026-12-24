//! Virtual disks under `tests/.tmp/`, made and attached with `diskpart`. Needs an administrator;
//! without one the test says so and ends, and `HANGAR_REQUIRE_VSS` (the CI runner) makes that a
//! failure. No disk of the computer is touched: a new disk is only taken when it is a virtual one
//! of exactly the size just made.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::Arc;

use super::*;
use crate::disks::write::{self, memory::Image};
use crate::testutil::{vss_lock, vss_required, TempDir};

const MIB: u64 = 1024 * 1024;

fn diskpart(folder: &Path, lines: &[String]) -> String {
    let script = folder.join("diskpart.txt");
    std::fs::write(&script, lines.join("\r\n") + "\r\n").unwrap();
    let ran = Command::new("diskpart")
        .arg("/s")
        .arg(&script)
        .output()
        .expect("diskpart runs");
    let said = String::from_utf8_lossy(&ran.stdout).into_owned();
    assert!(
        ran.status.success(),
        "diskpart failed for {lines:?}: {said}"
    );
    said
}

/// A virtual disk that is detached when dropped.
struct Virtual {
    folder: PathBuf,
    file: PathBuf,
    attached: bool,
}

impl Virtual {
    fn create(folder: &Path, name: &str, mib: u64) -> Self {
        let file = folder.join(name);
        // diskpart does not take the `\\?\` form of a path.
        let file = PathBuf::from(file.to_string_lossy().trim_start_matches(r"\\?\"));
        let made = format!(
            "create vdisk file=\"{}\" maximum={mib} type=expandable",
            file.display()
        );
        diskpart(folder, &[made]);
        Self {
            folder: folder.to_owned(),
            file,
            attached: false,
        }
    }

    fn select(&self) -> String {
        format!("select vdisk file=\"{}\"", self.file.display())
    }

    fn run(&self, lines: &[&str]) {
        let mut all = vec![self.select()];
        all.extend(lines.iter().map(|line| (*line).to_owned()));
        diskpart(&self.folder, &all);
    }

    /// Attaches it and finds the disk that appeared.
    fn attach(&mut self, bytes: u64) -> DiskInfo {
        let before: Vec<String> = list(Duration::from_secs(10))
            .into_iter()
            .map(|disk| disk.path)
            .collect();
        self.run(&["attach vdisk"]);
        self.attached = true;
        let mut seen = Vec::new();
        for _ in 0..60 {
            seen = list(Duration::from_secs(10));
            let new = seen.iter().find(|disk| {
                !before.contains(&disk.path)
                    && disk.id.bytes == bytes
                    && disk.model.contains("Virtual")
            });
            if let Some(disk) = new {
                eprintln!("MEASURED virtual disk: {} bytes", disk.id.bytes);
                return disk.clone();
            }
            std::thread::sleep(Duration::from_millis(500));
        }
        // Never the list itself: it names the serial numbers of the disks of this computer.
        panic!(
            "the attached virtual disk of {bytes} bytes is not among the {} listed",
            seen.len()
        );
    }

    fn detach(&mut self) {
        if self.attached {
            self.run(&["detach vdisk"]);
            self.attached = false;
        }
    }
}

impl Drop for Virtual {
    fn drop(&mut self) {
        if self.attached {
            let script = self.folder.join("diskpart.txt");
            let _ = std::fs::write(&script, format!("{}\r\ndetach vdisk\r\n", self.select()));
            let _ = Command::new("diskpart").arg("/s").arg(&script).output();
        }
    }
}

/// The volume of the NTFS partition of a disk, mounted into `folder`.
fn mount(disk: &DiskInfo, folder: &Path) -> String {
    let number = number_of(&disk.path).unwrap();
    for _ in 0..60 {
        let found = volumes(Duration::from_secs(10))
            .found
            .into_iter()
            .find(|volume| {
                volume.file_system.as_deref() == Some("NTFS")
                    && volume.extents.iter().any(|extent| extent.0 == number)
            });
        if let Some(volume) = found {
            std::fs::create_dir_all(folder).unwrap();
            let folder = folder.to_string_lossy();
            let folder = folder.trim_start_matches(r"\\?\");
            // A volume that already has this mount point answers with an error.
            let _ = Command::new("mountvol")
                .arg(folder)
                .arg(&volume.name)
                .output();
            return volume.name;
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    panic!("no NTFS volume appears on {}", disk.path);
}

fn on_disk(number: u32) -> Volume {
    Volume {
        name: format!(r"\\?\Volume{{{number}}}\"),
        extents: vec![(number, MIB, MIB)],
        mounts: Vec::new(),
        file_system: None,
        locked: false,
    }
}

fn probed(number: u32) -> Probed {
    Probed {
        number,
        told: Told {
            model: "test".to_owned(),
            serial: format!("S{number}"),
            removable: false,
            bytes: 64 * MIB,
            sector: 512,
        },
        entries: Vec::new(),
        read_only: false,
    }
}

#[test]
fn a_question_that_hangs_makes_the_answer_incomplete() {
    // Keys no other test uses: what hangs stays noted.
    let asked = probe_all(vec![91_001u32, 91_002], Duration::from_millis(300), |key| {
        if key == 91_002 {
            std::thread::sleep(Duration::from_secs(5));
        }
        Answer::Is(key)
    });
    assert_eq!((asked.found, asked.complete), (vec![91_001], false));
    let asked = probe_all(vec![91_003u32], Duration::from_secs(5), |_| {
        Answer::<u32>::Failed
    });
    assert!(!asked.complete);
    let asked = probe_all(vec![91_004u32], Duration::from_secs(5), |_| {
        Answer::<u32>::Nothing
    });
    assert!(asked.complete && asked.found.is_empty());
}

#[test]
fn no_disk_is_a_target_while_something_of_the_computer_is_not_known() {
    let known = |system| Known {
        rights: true,
        system,
        own: None,
    };
    let listed = |drives: bool, volumes: bool, system: Option<Vec<u32>>| {
        let volumes = Asked {
            found: vec![on_disk(0)],
            complete: volumes,
        };
        let disks = assemble(vec![probed(0), probed(1)], drives, &volumes, &known(system));
        disks[1].no_restore
    };
    assert_eq!(listed(true, true, Some(vec![0])), None);
    assert_eq!(listed(true, false, Some(vec![0])), Some(DiskRefusal::InUse));
    assert_eq!(listed(true, true, None), Some(DiskRefusal::InUse));
    assert_eq!(
        listed(false, true, Some(vec![0])),
        Some(DiskRefusal::NoIdentity)
    );
}

#[test]
fn a_disk_is_written_only_when_every_volume_has_answered() {
    let volumes = |complete| Asked {
        found: vec![on_disk(0), on_disk(1)],
        complete,
    };
    let system = |_: &[Volume]| Some(vec![0]);
    let on = may_write(volumes(true), system, 1).expect("may");
    assert_eq!(on.len(), 1);
    assert!(may_write(volumes(false), system, 1).is_err());
    assert!(may_write(volumes(true), |_| None, 1).is_err());
    assert!(matches!(
        may_write(volumes(true), system, 0),
        Err(DiskError::Refused(DiskRefusal::System))
    ));
    // Without the volume of Windows there is nothing to say which disks hold the system.
    assert_eq!(system_disks(&[on_disk(0)]), None);
}

/// A device identification page with one identifier per `(type, bytes)`.
fn identifiers(of: &[(u32, &[u8])]) -> Vec<u8> {
    let mut page = vec![0u8; 12];
    page[8..12].copy_from_slice(&(of.len() as u32).to_le_bytes());
    for (kind, bytes) in of {
        let next = 16 + bytes.len().next_multiple_of(4);
        let mut one = vec![0u8; next];
        one[4..8].copy_from_slice(&kind.to_le_bytes());
        one[8..10].copy_from_slice(&(bytes.len() as u16).to_le_bytes());
        one[10..12].copy_from_slice(&(next as u16).to_le_bytes());
        one[16..16 + bytes.len()].copy_from_slice(bytes);
        page.extend(one);
    }
    page
}

#[test]
fn only_an_identifier_that_is_one_of_a_kind_stands_for_a_serial_number() {
    // A vendor's own text, then the T10 name: both the same on every disk of a model.
    let common = identifiers(&[(0, b"generic"), (1, b"ATA disk")]);
    assert_eq!(identifier_in(&common), None);
    for kind in [2, 3] {
        let page = identifiers(&[(1, b"ATA disk"), (kind, &[0x50, 0x0a, 1, 2])]);
        assert_eq!(identifier_in(&page), Some("500a0102".to_owned()));
    }
}

#[test]
fn a_truth_value_of_a_driver_is_read_as_the_byte_it_is() {
    let mut answer = vec![0u8; size_of::<STORAGE_DEVICE_DESCRIPTOR>()];
    answer[std::mem::offset_of!(STORAGE_DEVICE_DESCRIPTOR, RemovableMedia)] = 2;
    assert!(descriptor(&answer).expect("read").removable);
}

fn content(number: u32) -> Vec<u8> {
    (0..300_000 + number * 1000)
        .map(|at| (at.wrapping_mul(31) + number) as u8)
        .collect()
}

#[test]
fn a_virtual_disk_is_backed_up_while_written_to_and_comes_back_on_another_one() {
    if !elevated() {
        assert!(
            !vss_required(),
            "HANGAR_REQUIRE_VSS is set and the test is not run by an administrator"
        );
        eprintln!("SKIPPED, virtual disks need an administrator");
        return;
    }
    let _turn = vss_lock();
    let dir = TempDir::new("disks-vhd");
    let size = 256 * MIB;
    let mut first = Virtual::create(dir.path(), "a.vhdx", 256);
    let mut second = Virtual::create(dir.path(), "b.vhdx", 320);
    let disk = first.attach(size);
    first.run(&[
        "convert gpt",
        "create partition efi size=50",
        "format fs=fat32 quick",
        "create partition primary",
        "format fs=ntfs quick label=HBTEST",
    ]);
    let mounted = dir.path().join("volume-a");
    mount(&disk, &mounted);
    for number in 0..8 {
        std::fs::write(mounted.join(format!("file{number}.bin")), content(number)).unwrap();
    }
    // Written to all the while the disk is read.
    let stop = Arc::new(AtomicBool::new(false));
    let writer = {
        let (stop, mounted) = (stop.clone(), mounted.clone());
        std::thread::spawn(move || {
            let mut number = 0u32;
            while !stop.load(Relaxed) {
                let file = mounted.join(format!("busy{}.bin", number % 4));
                let _ = std::fs::write(file, content(number % 16));
                number += 1;
            }
        })
    };
    // Listed again, now with its partitions.
    let listed = list(Duration::from_secs(10))
        .into_iter()
        .find(|now| now.path == disk.path)
        .expect("the virtual disk is listed");
    let mut source = open_source(&listed, &|| false)
        .unwrap_or_else(|error| panic!("the virtual disk cannot be opened for an image: {error}"));
    let mut read_error = None;
    let mut image = Image::read(source.len(), 16 * 1024, |at, len| {
        if source.is_free(at, len) {
            return None;
        }
        match source.read_at(at, len) {
            Ok(bytes) => Some(bytes),
            Err(error) => {
                read_error.get_or_insert(error.to_string());
                None
            }
        }
    });
    let finished = source.finish();
    drop(source);
    stop.store(true, Relaxed);
    writer.join().unwrap();
    assert_eq!(read_error, None, "a block of the disk cannot be read");
    finished.expect("the partition table did not change");
    first.detach();

    let target = second.attach(320 * MIB);
    {
        let mut held = open_target(&target)
            .unwrap_or_else(|error| panic!("the second virtual disk cannot be opened: {error}"));
        let plan = write::prepare(&mut image, held.len(), held.sector()).unwrap();
        write::write(&mut image, held.as_mut(), &plan, 0, &mut |_| Ok(()))
            .expect("the image is written and every block checks");
    }
    // Attached anew, so that the system reads everything from the disk.
    second.detach();
    let target = second.attach(320 * MIB);
    let restored = dir.path().join("volume-b");
    let volume = mount(&target, &restored);
    let checked = Command::new("chkdsk")
        .arg(volume.trim_end_matches('\\'))
        .output()
        .expect("chkdsk runs");
    assert!(
        checked.status.success(),
        "chkdsk finds errors: {}",
        String::from_utf8_lossy(&checked.stdout)
    );
    for number in 0..8 {
        let back = std::fs::read(restored.join(format!("file{number}.bin")))
            .unwrap_or_else(|error| panic!("file{number}.bin is not back: {error}"));
        assert!(back == content(number), "file{number}.bin differs");
    }
}
