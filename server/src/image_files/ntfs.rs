//! Folders and files of an NTFS volume.
//!
//! The `ntfs` crate checks and reads the records of the file table, their attributes and data runs.
//! This module does what it leaves out or gets wrong: values in several pieces, bytes that were
//! never written (they are zeros, the disk holds what was there before), folders of every size, and
//! the reasons why a file cannot be read. What does not fit together is damage, never a guess.

use std::collections::HashSet;

use hangar_backup_protocol::disk::ImageUnreadable;
use ntfs::attribute_value::NtfsAttributeValue;
use ntfs::structured_values::NtfsAttributeList;
use ntfs::{
    Ntfs, NtfsAttribute, NtfsAttributeFlags, NtfsAttributeType, NtfsError, NtfsFile, NtfsFileFlags,
};

use super::folder::{Names, Reader};
use super::quiet::catch;
use super::volume::{Extent, Volume, BOOT_BYTES};

/// The first records belong to the file system itself.
pub const FIRST_FILE: u64 = 24;
pub const ROOT: u64 = 5;
/// A file in so many pieces takes 8 MiB to describe, and as much again while it is put together. The
/// file table is one, too, and stays in memory.
const MAX_EXTENTS: usize = 250_000;
/// Of an attribute list, as Windows has it.
const MAX_LIST_BYTES: u64 = 256 * 1024;
/// Entries of one, known or not; none is shorter than 26 bytes.
const MAX_LISTED: usize = 10_000;
/// Memory for the names of a folder, or of all folders a ZIP is in at the time. About 500,000 names
/// of usual length.
pub const MAX_NAMES_BYTES: usize = 48 * 1024 * 1024;
const INDEX_RECORD_BYTES: std::ops::RangeInclusive<u32> = 512..=65536;
/// No NTFS volume is larger.
const MAX_FILE_BYTES: u64 = 1 << 53;

/// Of `$STANDARD_INFORMATION`.
const SPARSE: u32 = 0x200;
const REPARSE: u32 = 0x400;
const OFFLINE: u32 = 0x1000;

/// Another folder or drive, a symbolic link, one of the Linux subsystem.
const LINKS: [u32; 3] = [0xA000_0003, 0xA000_000C, 0xA000_001D];
/// Compressed by the system (WOF, CompactOS): the content itself is all zeros.
const COMPRESSED_FILE: u32 = 0x8000_0017;
/// A file of a cloud service; the bits in the middle differ.
const CLOUD: u32 = 0x9000_001A;
const CLOUD_MASK: u32 = 0xFFFF_0FFF;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fault {
    /// The bytes could not be read. The disk knows whether it failed; if not, they lie outside.
    Read,
    NotFound,
    Unreadable(ImageUnreadable),
    /// More, deeper or longer than this server reads.
    Limit,
}

const DAMAGED: Fault = Fault::Unreadable(ImageUnreadable::Damaged);
const UNSUPPORTED: Fault = Fault::Unreadable(ImageUnreadable::Unsupported);

impl From<std::io::Error> for Fault {
    fn from(_: std::io::Error) -> Self {
        Self::Read
    }
}

impl From<NtfsError> for Fault {
    fn from(error: NtfsError) -> Self {
        match error {
            NtfsError::Io(_) => Self::Read,
            _ => DAMAGED,
        }
    }
}

/// The content of a file.
#[derive(Debug)]
pub struct Content {
    pub bytes: u64,
    kept: Kept,
}

#[cfg(test)]
impl Content {
    pub fn pieces(&self) -> usize {
        match &self.kept {
            Kept::Inline(_) => 0,
            Kept::Extents { extents, .. } => extents.len(),
        }
    }
}

#[derive(Debug)]
enum Kept {
    Inline(Vec<u8>),
    /// From `written` on it reads as zeros, whatever the disk holds there.
    Extents {
        extents: Vec<Extent>,
        written: u64,
    },
}

#[derive(Debug)]
pub enum NodeKind {
    Folder,
    Link,
    /// `Err`: why its content cannot be read.
    File {
        bytes: u64,
        content: Result<Content, ImageUnreadable>,
        /// It has more than one content (alternate data streams).
        has_streams: bool,
    },
}

#[derive(Debug)]
pub struct Node {
    pub kind: NodeKind,
    /// In steps of 100 ns since 1601.
    pub modified: u64,
}

/// An attribute with all its pieces.
struct Joined {
    flags: NtfsAttributeFlags,
    bytes: u64,
    kept: Kept,
}

pub struct FileSystem {
    ntfs: Ntfs,
    volume: Volume,
    records: u64,
}

impl FileSystem {
    pub fn volume(&mut self) -> &mut Volume {
        &mut self.volume
    }

    pub fn into_disk(self) -> super::blocks::Disk {
        self.volume.disk
    }

    /// Gives the volume back when it holds no file system this server reads.
    pub fn open(mut volume: Volume) -> Result<Self, Box<(Volume, Fault)>> {
        let started = catch(|| start(&mut volume));
        match started.unwrap_or(Err(DAMAGED)) {
            Ok((ntfs, records)) => Ok(Self {
                ntfs,
                volume,
                records,
            }),
            Err(fault) => Err(Box::new((volume, fault))),
        }
    }

    pub fn label(&mut self) -> Option<String> {
        let read = || self.ntfs.volume_name(&mut self.volume)?.ok();
        let label = catch(read)??;
        let label = label.name().to_string_lossy();
        (!label.is_empty() && !label.contains(char::is_control)).then_some(label)
    }

    /// What a record is. `sequence` tells whether it still belongs to the file it was named for.
    pub fn node(&mut self, number: u64, sequence: u16) -> Result<Node, Fault> {
        // What the crate stumbles over in this file is no reason to refuse the others.
        catch(|| self.read_node(number, sequence)).unwrap_or(Err(DAMAGED))
    }

    fn read_node(&mut self, number: u64, sequence: u16) -> Result<Node, Fault> {
        let (ntfs, volume) = (&self.ntfs, &mut self.volume);
        let file = File::open(ntfs, volume, self.records, number, sequence)?;
        let standard = join(
            ntfs,
            volume,
            &file,
            NtfsAttributeType::StandardInformation,
            "",
        )?;
        let Some(Kept::Inline(standard)) = standard.map(|joined| joined.kept) else {
            return Err(DAMAGED);
        };
        let modified = u64::from_le_bytes(array(&standard, 8)?);
        let attributes = u32::from_le_bytes(array(&standard, 32)?);
        let mut tag = reparse_tag(ntfs, volume, &file)?;
        if tag.is_none() && attributes & REPARSE != 0 {
            tag = Some(0);
        }
        if tag.is_some_and(|tag| LINKS.contains(&tag)) {
            return Ok(Node {
                kind: NodeKind::Link,
                modified,
            });
        }
        if file.record.is_directory() {
            return Ok(Node {
                kind: NodeKind::Folder,
                modified,
            });
        }
        let has_streams = file.has_streams()?;
        let data = join(ntfs, volume, &file, NtfsAttributeType::Data, "")?.ok_or(DAMAGED)?;
        let bytes = data.bytes;
        let content = match why_unreadable(&data, tag, attributes) {
            Some(why) => Err(why),
            None => Ok(Content {
                bytes,
                kept: data.kept,
            }),
        };
        Ok(Node {
            kind: NodeKind::File {
                bytes,
                content,
                has_streams,
            },
            modified,
        })
    }

    /// The names in a folder, in `most` bytes of memory.
    pub fn names(&mut self, number: u64, sequence: u16, most: usize) -> Result<Names, Fault> {
        catch(|| self.read_names(number, sequence, most)).unwrap_or(Err(DAMAGED))
    }

    fn read_names(&mut self, number: u64, sequence: u16, most: usize) -> Result<Names, Fault> {
        let (ntfs, volume) = (&self.ntfs, &mut self.volume);
        let file = File::open(ntfs, volume, self.records, number, sequence)?;
        if !file.record.is_directory() {
            return Err(Fault::NotFound);
        }
        let root = join(ntfs, volume, &file, NtfsAttributeType::IndexRoot, "$I30")?;
        let Some(Kept::Inline(root)) = root.map(|joined| joined.kept) else {
            return Err(DAMAGED);
        };
        let record_bytes = u32::from_le_bytes(array(&root, 8)?);
        if !record_bytes.is_power_of_two() || !INDEX_RECORD_BYTES.contains(&record_bytes) {
            return Err(DAMAGED);
        }
        let records = join(
            ntfs,
            volume,
            &file,
            NtfsAttributeType::IndexAllocation,
            "$I30",
        )?;
        // A record smaller than a cluster is named by its sector.
        let unit = match ntfs.cluster_size() {
            cluster if cluster <= record_bytes => cluster,
            _ => 512,
        };
        let mut names = Reader::new(number == ROOT, most);
        names.read(root.get(16..).ok_or(DAMAGED)?)?;
        // Each record once: a damaged one may name the one it hangs on.
        let mut seen = HashSet::new();
        let mut record = vec![0; record_bytes as usize];
        while let Some(place) = names.below.pop() {
            let Some(Joined {
                bytes,
                kept: Kept::Extents { extents, written },
                ..
            }) = &records
            else {
                return Err(DAMAGED);
            };
            let at = place.checked_mul(u64::from(unit)).ok_or(DAMAGED)?;
            let end = at.checked_add(u64::from(record_bytes)).ok_or(DAMAGED)?;
            if !seen.insert(place) || end > *bytes.min(written) {
                return Err(DAMAGED);
            }
            volume.read_extents(extents, at, &mut record)?;
            put_ends_back(&mut record, b"INDX").ok_or(DAMAGED)?;
            if u64::from_le_bytes(array(&record, 16)?) != place {
                return Err(DAMAGED);
            }
            names.read(&record[24..])?;
        }
        Ok(names.end())
    }

    /// Bytes of a file from `at` on, all of `out`.
    pub fn read(&mut self, content: &Content, at: u64, out: &mut [u8]) -> Result<(), Fault> {
        let end = at.checked_add(out.len() as u64).ok_or(DAMAGED)?;
        if end > content.bytes {
            return Err(DAMAGED);
        }
        match &content.kept {
            Kept::Inline(bytes) => out.copy_from_slice(&bytes[at as usize..end as usize]),
            Kept::Extents { extents, written } => {
                let len = written.saturating_sub(at).min(out.len() as u64) as usize;
                let (kept, zeros) = out.split_at_mut(len);
                self.volume.read_extents(extents, at, kept)?;
                zeros.fill(0);
            }
        }
        Ok(())
    }
}

/// Finds the whole file table, which the crate then reads everything through.
fn start(volume: &mut Volume) -> Result<(Ntfs, u64), Fault> {
    let mut boot = [0; BOOT_BYTES];
    volume.read_into(0, &mut boot)?;
    if boot[3..11] != *b"NTFS    " {
        return Err(UNSUPPORTED);
    }
    let ntfs = Ntfs::new(&mut std::io::Cursor::new(boot))?;
    let (cluster, record_bytes) = (ntfs.cluster_size(), ntfs.file_record_size());
    if ntfs.size() > volume.len {
        return Err(DAMAGED);
    }
    if !(1024..=4096).contains(&record_bytes) || !record_bytes.is_power_of_two() {
        return Err(UNSUPPORTED);
    }
    let first = ntfs.mft_position().value().ok_or(DAMAGED)?.get();
    volume.table = vec![Extent {
        start: 0,
        len: u64::from(record_bytes),
        place: Some(first),
    }];
    volume.set_table(boot, cluster, record_bytes, 1);
    let patched = Ntfs::new(volume)?;

    let table = record(&patched, volume, 1, 0)?;
    let base = piece_of(&patched, volume, &table, NtfsAttributeType::Data, None)?;
    let Kept::Extents { extents, written } = base.kept else {
        return Err(DAMAGED);
    };
    // The first piece describes itself: the record it was read from is its own first one.
    if extents.first().and_then(|extent| extent.place) != Some(first) || base.lowest != 0 {
        return Err(DAMAGED);
    }
    let records = base.bytes.min(written) / u64::from(record_bytes);
    if records <= FIRST_FILE || base.bytes > MAX_FILE_BYTES {
        return Err(DAMAGED);
    }
    volume.table = extents;
    volume.set_table(boot, cluster, record_bytes, records);

    // Records that describe later pieces lie in earlier ones.
    let table = File::open(&patched, volume, records, 0, 0)?;
    for entry in table.entries(NtfsAttributeType::Data, "") {
        if entry.lowest == 0 {
            continue;
        }
        let piece = table.piece(&patched, volume, entry)?;
        let mut all = std::mem::take(&mut volume.table);
        append(&mut all, piece, cluster)?;
        volume.table = all;
    }
    if total(&volume.table) < records * u64::from(record_bytes)
        || volume.table.iter().any(|extent| extent.place.is_none())
    {
        return Err(DAMAGED);
    }
    Ok((patched, records))
}

fn total(extents: &[Extent]) -> u64 {
    extents.last().map_or(0, |last| last.start + last.len)
}

/// Where an attribute list says a piece of an attribute is.
struct Entry {
    ty: NtfsAttributeType,
    name: String,
    lowest: u64,
    record: u64,
    sequence: u16,
    instance: u16,
}

/// A file with the list of its attributes, when they need more than one record.
struct File<'n> {
    record: NtfsFile<'n>,
    records: u64,
    list: Option<Vec<Entry>>,
}

/// Part of an attribute, as one record has it.
struct Piece {
    lowest: u64,
    flags: NtfsAttributeFlags,
    /// Of the whole attribute; only the first piece says it.
    bytes: u64,
    kept: Kept,
}

fn record<'n>(
    ntfs: &'n Ntfs,
    volume: &mut Volume,
    records: u64,
    number: u64,
) -> Result<NtfsFile<'n>, Fault> {
    if number >= records {
        return Err(DAMAGED);
    }
    let file = ntfs.file(volume, number)?;
    match file.flags().contains(NtfsFileFlags::IN_USE) {
        true => Ok(file),
        false => Err(DAMAGED),
    }
}

/// The bytes of a record, for the fields the crate does not give away.
fn bytes_of(ntfs: &Ntfs, volume: &mut Volume, number: u64) -> Result<Vec<u8>, Fault> {
    let len = ntfs.file_record_size();
    let table = std::mem::take(&mut volume.table);
    let mut bytes = vec![0; len as usize];
    let read = volume.read_extents(&table, number * u64::from(len), &mut bytes);
    volume.table = table;
    read?;
    put_ends_back(&mut bytes, b"FILE").ok_or(DAMAGED)?;
    Ok(bytes)
}

/// The last two bytes of every sector are written elsewhere in a record, and a mark in their place:
/// one that differs was written only half. `None` for damage.
fn put_ends_back(record: &mut [u8], signature: &[u8; 4]) -> Option<()> {
    if record.get(..4)? != signature {
        return None;
    }
    let marks = usize::from(u16::from_le_bytes(record.get(4..6)?.try_into().ok()?));
    let count = usize::from(u16::from_le_bytes(record.get(6..8)?.try_into().ok()?));
    if count != record.len() / 512 + 1 {
        return None;
    }
    let ends = record.get(marks..marks + count * 2)?.to_vec();
    let (mark, ends) = ends.split_at(2);
    for (sector, end) in record.chunks_mut(512).zip(ends.chunks(2)) {
        let last = sector.get_mut(510..)?;
        if last != mark {
            return None;
        }
        last.copy_from_slice(end);
    }
    Some(())
}

impl<'n> File<'n> {
    fn open(
        ntfs: &'n Ntfs,
        volume: &mut Volume,
        records: u64,
        number: u64,
        sequence: u16,
    ) -> Result<Self, Fault> {
        let record = record(ntfs, volume, records, number)?;
        if sequence != 0 && record.sequence_number() != sequence {
            return Err(DAMAGED);
        }
        // Not one that only carries more of another file.
        if u64::from_le_bytes(array(&bytes_of(ntfs, volume, number)?, 32)?) != 0 {
            return Err(DAMAGED);
        }
        let mut list = None;
        for attribute in record.attributes_raw() {
            let attribute = attribute?;
            if !matches!(attribute.ty(), Ok(NtfsAttributeType::AttributeList)) {
                continue;
            }
            check_len(&attribute)?;
            if list.is_some() || attribute.value_length() > MAX_LIST_BYTES {
                return Err(DAMAGED);
            }
            let mut entries = attribute
                .structured_value::<_, NtfsAttributeList>(volume)?
                .entries();
            let mut all = Vec::new();
            let mut count = 0;
            while let Some(entry) = entries.next(volume) {
                let entry = entry?;
                count += 1;
                if count > MAX_LISTED {
                    return Err(DAMAGED);
                }
                // Kinds this server does not know do not matter to it.
                let Ok(ty) = entry.ty() else {
                    continue;
                };
                all.push(Entry {
                    ty,
                    name: entry.name().to_string_lossy(),
                    lowest: u64::try_from(entry.lowest_vcn().value()).map_err(|_| DAMAGED)?,
                    record: entry.base_file_reference().file_record_number(),
                    sequence: entry.base_file_reference().sequence_number(),
                    instance: entry.instance(),
                });
            }
            list = Some(all);
        }
        Ok(Self {
            record,
            records,
            list,
        })
    }

    fn entries<'a>(
        &'a self,
        ty: NtfsAttributeType,
        name: &'a str,
    ) -> impl Iterator<Item = &'a Entry> {
        let all = self.list.iter().flatten();
        all.filter(move |entry| entry.ty == ty && entry.name == name)
    }

    fn piece(&self, ntfs: &Ntfs, volume: &mut Volume, entry: &Entry) -> Result<Piece, Fault> {
        let own = self.record.file_record_number();
        let place = (entry.name.as_str(), entry.instance);
        let piece = if entry.record == own {
            piece_of(ntfs, volume, &self.record, entry.ty, Some(place))?
        } else {
            let other = record(ntfs, volume, self.records, entry.record)?;
            let base = u64::from_le_bytes(array(&bytes_of(ntfs, volume, entry.record)?, 32)?);
            if other.sequence_number() != entry.sequence || base & 0xFFFF_FFFF_FFFF != own {
                return Err(DAMAGED);
            }
            piece_of(ntfs, volume, &other, entry.ty, Some(place))?
        };
        match piece.lowest == entry.lowest {
            true => Ok(piece),
            false => Err(DAMAGED),
        }
    }

    /// Whether there is content beside the one the file is read as.
    fn has_streams(&self) -> Result<bool, Fault> {
        if let Some(list) = &self.list {
            let mut entries = list.iter();
            return Ok(entries.any(|it| it.ty == NtfsAttributeType::Data && !it.name.is_empty()));
        }
        for attribute in self.record.attributes_raw() {
            let attribute = attribute?;
            if matches!(attribute.ty(), Ok(NtfsAttributeType::Data)) && attribute.name_length() > 0
            {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

/// The crate reads the fields behind the first ones without looking.
fn check_len(attribute: &NtfsAttribute) -> Result<(), Fault> {
    let least = if attribute.is_resident() { 24 } else { 64 };
    match attribute.attribute_length() >= least {
        true => Ok(()),
        false => Err(DAMAGED),
    }
}

/// An attribute of this record: the unnamed one, or that with this name and number.
fn piece_of(
    ntfs: &Ntfs,
    volume: &mut Volume,
    file: &NtfsFile,
    ty: NtfsAttributeType,
    place: Option<(&str, u16)>,
) -> Result<Piece, Fault> {
    find_piece(
        ntfs,
        volume,
        file,
        ty,
        place.map_or("", |it| it.0),
        place.map(|it| it.1),
    )?
    .ok_or(DAMAGED)
}

fn find_piece(
    ntfs: &Ntfs,
    volume: &mut Volume,
    file: &NtfsFile,
    ty: NtfsAttributeType,
    name: &str,
    instance: Option<u16>,
) -> Result<Option<Piece>, Fault> {
    for attribute in file.attributes_raw() {
        let attribute = attribute?;
        if !attribute.ty().is_ok_and(|its| its == ty)
            || instance.is_some_and(|its| its != attribute.instance())
            || attribute.name()?.to_string_lossy() != name
        {
            continue;
        }
        check_len(&attribute)?;
        let flags = attribute.flags();
        let runs = match attribute.value(volume)? {
            NtfsAttributeValue::Resident(value) => {
                return Ok(Some(Piece {
                    lowest: 0,
                    flags,
                    bytes: value.len(),
                    kept: Kept::Inline(value.data().to_vec()),
                }));
            }
            NtfsAttributeValue::NonResident(value) => value.data_runs(),
            NtfsAttributeValue::AttributeListNonResident(_) => return Err(DAMAGED),
        };
        let record = bytes_of(ntfs, volume, file.file_record_number())?;
        let (own, its) = (file.position().value(), attribute.position().value());
        let offset = own
            .zip(its)
            .and_then(|(own, its)| its.get().checked_sub(own.get()));
        let offset = usize::try_from(offset.ok_or(DAMAGED)?).map_err(|_| DAMAGED)?;
        let field = |at: usize| array(&record, offset + at).map(u64::from_le_bytes);
        let (lowest, highest) = (field(16)?, field(24)?);
        let mut extents = Vec::new();
        for run in runs {
            let run = run.map_err(Fault::from)?;
            let place = run.data_position().value().map(|place| place.get());
            let len = run.allocated_size();
            let is_inside =
                |place: u64| place.checked_add(len).is_some_and(|end| end <= volume.len);
            let start = total(&extents);
            if place.is_some_and(|place| !is_inside(place)) || len > MAX_FILE_BYTES - start {
                return Err(DAMAGED);
            }
            extents.push(Extent { start, len, place });
        }
        // An empty one ends before it begins.
        let clusters = highest.wrapping_add(1).checked_sub(lowest).ok_or(DAMAGED)?;
        if clusters.checked_mul(u64::from(ntfs.cluster_size())) != Some(total(&extents)) {
            return Err(DAMAGED);
        }
        return Ok(Some(Piece {
            lowest,
            flags,
            bytes: field(48)?,
            kept: Kept::Extents {
                extents,
                written: field(56)?,
            },
        }));
    }
    Ok(None)
}

/// Adds the piece that has to come next.
fn append(all: &mut Vec<Extent>, piece: Piece, cluster: u32) -> Result<(), Fault> {
    let Kept::Extents { extents, .. } = piece.kept else {
        return Err(DAMAGED);
    };
    let end = total(all);
    if piece.lowest.checked_mul(u64::from(cluster)) != Some(end) {
        return Err(DAMAGED);
    }
    if all.len() + extents.len() > MAX_EXTENTS {
        return Err(Fault::Limit);
    }
    if total(&extents) > MAX_FILE_BYTES - end {
        return Err(DAMAGED);
    }
    all.extend(extents.into_iter().map(|extent| Extent {
        start: end + extent.start,
        ..extent
    }));
    Ok(())
}

/// The whole attribute. `None` when the file has none of this kind and name.
fn join(
    ntfs: &Ntfs,
    volume: &mut Volume,
    file: &File,
    ty: NtfsAttributeType,
    name: &str,
) -> Result<Option<Joined>, Fault> {
    let mut first = None;
    let mut all: Vec<Extent> = Vec::new();
    if file.list.is_none() {
        first = find_piece(ntfs, volume, &file.record, ty, name, None)?;
    }
    for entry in file.entries(ty, name) {
        let piece = file.piece(ntfs, volume, entry)?;
        if first.is_none() {
            first = Some(piece);
            continue;
        }
        if all.is_empty() {
            let Some(Kept::Extents { extents, .. }) = first.as_mut().map(|piece| &mut piece.kept)
            else {
                return Err(DAMAGED);
            };
            all = std::mem::take(extents);
        }
        append(&mut all, piece, ntfs.cluster_size())?;
    }
    let Some(mut first) = first else {
        return Ok(None);
    };
    if first.lowest != 0 {
        return Err(DAMAGED);
    }
    if let Kept::Extents { extents, written } = &mut first.kept {
        if !all.is_empty() {
            *extents = all;
        }
        // Everything has a place, or is said to be zeros.
        if first.bytes > total(extents) || *written > first.bytes {
            return Err(DAMAGED);
        }
    }
    Ok(Some(Joined {
        flags: first.flags,
        bytes: first.bytes,
        kept: first.kept,
    }))
}

/// Whose content this really is, when it is not simply that of the file.
fn reparse_tag(ntfs: &Ntfs, volume: &mut Volume, file: &File) -> Result<Option<u32>, Fault> {
    let Some(point) = join(ntfs, volume, file, NtfsAttributeType::ReparsePoint, "")? else {
        return Ok(None);
    };
    let tag = match point.kept {
        Kept::Inline(bytes) => array(&bytes, 0)?,
        Kept::Extents { extents, written } if written >= 4 => {
            let mut tag = [0; 4];
            volume.read_extents(&extents, 0, &mut tag)?;
            tag
        }
        Kept::Extents { .. } => return Err(DAMAGED),
    };
    Ok(Some(u32::from_le_bytes(tag)))
}

fn why_unreadable(data: &Joined, tag: Option<u32>, attributes: u32) -> Option<ImageUnreadable> {
    let is_outside = matches!(data.kept, Kept::Extents { .. });
    if data.flags.contains(NtfsAttributeFlags::ENCRYPTED) {
        return Some(ImageUnreadable::Encrypted);
    }
    if tag == Some(COMPRESSED_FILE)
        || (is_outside && data.flags.contains(NtfsAttributeFlags::COMPRESSED))
    {
        return Some(ImageUnreadable::Compressed);
    }
    let is_whole = match &data.kept {
        Kept::Inline(_) => true,
        Kept::Extents { extents, written } => {
            *written == data.bytes && extents.iter().all(|extent| extent.place.is_some())
        }
    };
    match tag {
        None => None,
        // Its content is here only while the service keeps it here. Every byte was written then,
        // and nothing says it was given back.
        Some(tag) if tag & CLOUD_MASK == CLOUD => {
            let is_here = is_whole && attributes & (SPARSE | OFFLINE) == 0;
            (!is_here).then_some(ImageUnreadable::Unsupported)
        }
        // What the point means is not known here, so the content may not be the file's.
        Some(_) => Some(ImageUnreadable::Unsupported),
    }
}

fn array<const N: usize>(bytes: &[u8], at: usize) -> Result<[u8; N], Fault> {
    let part = bytes.get(at..at + N).ok_or(DAMAGED)?;
    part.try_into().map_err(|_| DAMAGED)
}
