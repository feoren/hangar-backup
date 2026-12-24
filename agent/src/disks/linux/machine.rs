//! Real disks, only in a virtual machine made for this test: it takes nothing but the four virtio
//! disks with the serial numbers below, and only runs when asked for by name with
//! `HANGAR_DISK_MACHINE=1`. Needs root, `sgdisk`, `mke2fs`, `mkswap`, `dmsetup` and `mount`.
//! How the machine is made is in `tools/disk-vm/`.

use std::os::unix::fs::FileExt as _;
use std::process::Command;

use super::*;
use crate::api::ApiError;
use crate::control::Halt;
use crate::disks::write::memory::Image;
use crate::disks::write::{self, Phase, WriteError};
use crate::disks::{open_source, open_target};

const MIB: u64 = 1024 * 1024;

fn run(program: &str, arguments: &[&str]) -> String {
    let ran = Command::new(program)
        .args(arguments)
        .output()
        .unwrap_or_else(|error| panic!("{program} does not run: {error}"));
    let said = format!(
        "{}{}",
        String::from_utf8_lossy(&ran.stdout),
        String::from_utf8_lossy(&ran.stderr)
    );
    assert!(ran.status.success(), "{program} {arguments:?}: {said}");
    said
}

fn disk(serial: &str) -> DiskInfo {
    let disks = crate::disks::list();
    let found = disks.iter().find(|disk| disk.id.serial == serial);
    found
        .unwrap_or_else(|| panic!("no disk {serial} among {disks:?}"))
        .clone()
}

/// A part of a disk, past every cache.
fn bytes(disk: &DiskInfo, at: u64, len: u64) -> Vec<u8> {
    run("sync", &[]);
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECT)
        .open(&disk.path)
        .unwrap();
    let mut device = Device::new(file, disk.id.bytes, disk.sector);
    let mut bytes = vec![0; len as usize];
    device.read(at, &mut bytes).unwrap();
    bytes
}

fn same(one: &DiskInfo, other: &DiskInfo, from: u64, to: u64) -> bool {
    (from..to).step_by(MIB as usize).all(|at| {
        let len = MIB.min(to - at);
        bytes(one, at, len) == bytes(other, at, len)
    })
}

fn image_of(id: &DiskId) -> Image {
    let (_, mut source) = open_source(id, &|| false).expect("the source opens");
    let image = Image::read(source.len(), 3, |at, len| {
        Some(source.read_at(at, len).expect("the disk is read"))
    });
    source.finish().expect("nothing changed meanwhile");
    image
}

fn restore(image: &mut Image, id: &DiskId) -> Result<(), WriteError> {
    let mut target = open_target(id, &[]).expect("the target opens");
    let plan = write::prepare(image, target.len(), target.sector())?;
    write::write(image, target.as_mut(), &plan, 0, &mut |_| Ok(()))
}

fn mounted_holds(partition: &str, content: &[u8]) {
    std::fs::create_dir_all("/mnt/check").unwrap();
    run(
        "mount",
        &["-t", "ext4", "-o", "ro", partition, "/mnt/check"],
    );
    let found = std::fs::read("/mnt/check/data.bin");
    run("umount", &["/mnt/check"]);
    assert!(found.unwrap() == content, "the file differs on {partition}");
}

fn refused_source(id: &DiskId) -> DiskRefusal {
    match open_source(id, &|| false) {
        Err(DiskError::Refused(refusal)) => refusal,
        Err(other) => panic!("another error: {other}"),
        Ok(_) => panic!("the disk was opened"),
    }
}

fn refused_target(id: &DiskId) -> DiskRefusal {
    match open_target(id, &[]) {
        Err(DiskError::Refused(refusal)) => refusal,
        Err(other) => panic!("another error: {other}"),
        Ok(_) => panic!("the disk was opened"),
    }
}

#[test]
#[ignore = "needs the virtual machine of tools/disk-vm"]
fn the_disks_of_a_virtual_machine_are_backed_up_and_written_back() {
    assert_eq!(
        std::env::var("HANGAR_DISK_MACHINE").as_deref(),
        Ok("1"),
        "only in the machine made for it"
    );
    let [first, same_size, larger, small] =
        ["HBTEST-A", "HBTEST-B", "HBTEST-C", "HBTEST-SMALL"].map(disk);
    for disk in [&first, &same_size, &larger, &small] {
        assert_eq!((disk.no_backup, disk.no_restore), (None, None), "{disk:?}");
    }

    // A GPT disk with a gap, an ext4 file system and a file in it.
    run(
        "sgdisk",
        &[
            "-n",
            "1:2048:+8M",
            "-t",
            "1:ef00",
            "-n",
            "2:0:-4M",
            &first.path,
        ],
    );
    let partition = format!("{}2", first.path);
    run("mke2fs", &["-q", "-t", "ext4", &partition]);
    let content: Vec<u8> = (0..5 * MIB).map(|at| (at * 13 % 255) as u8).collect();
    std::fs::create_dir_all("/mnt/first").unwrap();
    run("mount", &["-t", "ext4", &partition, "/mnt/first"]);
    std::fs::write("/mnt/first/data.bin", &content).unwrap();
    let listed = disk("HBTEST-A");
    assert_eq!(listed.no_backup, Some(DiskRefusal::InUse));
    assert_eq!(listed.partitions[1].mounts, ["/mnt/first"]);
    assert_eq!(refused_source(&first.id), DiskRefusal::InUse);
    assert_eq!(refused_target(&first.id), DiskRefusal::InUse);
    run("umount", &["/mnt/first"]);
    eprintln!("CHECKED a mounted disk is refused");

    let mut image = image_of(&first.id);
    let size = first.id.bytes;
    restore(&mut image, &same_size.id).expect("written and checked");
    assert!(same(&first, &same_size, 0, size), "not bit for bit");
    run("sgdisk", &["--verify", &same_size.path]);
    // The system has read the new table.
    mounted_holds(&format!("{}2", same_size.path), &content);
    eprintln!("CHECKED a disk of the same size comes back bit for bit");

    restore(&mut image, &larger.id).expect("written and checked");
    let verified = run("sgdisk", &["--verify", &larger.path]);
    assert!(verified.contains("No problems found"), "{verified}");
    // Everything between the two headers of the table and the second table of the image.
    assert!(same(&first, &larger, 1024, size));
    mounted_holds(&format!("{}2", larger.path), &content);
    eprintln!("CHECKED a larger disk gets the image and a table that reaches its end");

    // Broken off in the middle: no table, and it goes on from there.
    let mut resume = 0;
    {
        let mut target = open_target(&same_size.id, &[]).unwrap();
        let plan = write::prepare(&mut image, target.len(), target.sector()).unwrap();
        let ended = write::write(&mut image, target.as_mut(), &plan, 0, &mut |step| {
            resume = step.block;
            match step.phase == Phase::Writing && step.block == 30 {
                true => Err(ApiError::Halted(Halt::Cancelled)),
                false => Ok(()),
            }
        });
        assert!(matches!(ended, Err(WriteError::Stopped(_))), "{ended:?}");
    }
    assert!(bytes(&same_size, 0, MIB).iter().all(|byte| *byte == 0));
    assert!(disk("HBTEST-B").partitions.is_empty(), "a table is left");
    {
        let mut target = open_target(&same_size.id, &[]).unwrap();
        let plan = write::prepare(&mut image, target.len(), target.sector()).unwrap();
        write::write(&mut image, target.as_mut(), &plan, resume, &mut |_| Ok(())).expect("goes on");
    }
    assert!(same(&first, &same_size, 0, size));
    eprintln!("CHECKED a restore that broke off leaves no table and goes on");

    let target = open_target(&small.id, &[]).unwrap();
    let ended = write::prepare(&mut image, target.len(), target.sector());
    assert!(matches!(ended, Err(WriteError::TooSmall { .. })));
    drop(target);
    assert!(bytes(&small, 0, MIB).iter().all(|byte| *byte == 0));
    eprintln!("CHECKED a smaller disk is refused and not touched");

    // Held for reading, a partition cannot be mounted; a write past it is noticed.
    let (_, mut source) = open_source(&first.id, &|| false).unwrap();
    let mounted = Command::new("mount")
        .args(["-t", "ext4", &partition, "/mnt/first"])
        .output()
        .unwrap();
    assert!(!mounted.status.success(), "mounted while it is read");
    let other = OpenOptions::new().write(true).open(&first.path).unwrap();
    other.write_all_at(&[7; 512], size - 3 * MIB).unwrap();
    other.sync_all().unwrap();
    drop(other);
    assert!(matches!(source.finish(), Err(DiskError::Changed)));
    drop(source);
    eprintln!("CHECKED a disk written to while it is read fails the run");

    run("mkswap", &[&small.path]);
    run("swapon", &[&small.path]);
    assert_eq!(refused_source(&small.id), DiskRefusal::InUse);
    assert_eq!(refused_target(&small.id), DiskRefusal::InUse);
    run("swapoff", &[&small.path]);
    eprintln!("CHECKED a disk swapped on is refused");

    // As LVM and dm-crypt hold a disk.
    let table = format!("0 8192 linear {} 0", small.path);
    run("dmsetup", &["create", "held", "--table", &table]);
    assert_eq!(refused_source(&small.id), DiskRefusal::InUse);
    assert_eq!(refused_target(&small.id), DiskRefusal::InUse);
    run("dmsetup", &["remove", "held"]);
    eprintln!("CHECKED a mapped disk is refused");

    std::fs::create_dir_all("/boot").unwrap();
    run(
        "mount",
        &["-t", "ext4", &format!("{}2", larger.path), "/boot"],
    );
    assert_eq!(disk("HBTEST-C").no_restore, Some(DiskRefusal::System));
    assert_eq!(refused_target(&larger.id), DiskRefusal::System);
    run("umount", &["/boot"]);
    eprintln!("CHECKED the disk of the system is refused");
    eprintln!("DONE");
}
