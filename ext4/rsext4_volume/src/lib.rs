//! **An `rsext4` mount as `ext4_server`'s [`Volume`]**, over any block device the server can read.
//! The test harness's server path (`ext4-oracle/ext4_oracle`, `bin/ext4_oracle_server.rs`) serves an image
//! file through it, the ext4 fuzz targets (`ext4-oracle/ext4_oracle_fuzz`) serve the generated corpus
//! through it, and the ext4 server program (`ext4_server_program`) serves a block device through
//! it, under QEMU today, so all three judge the same adapter. The test harness's write path
//! (`bin/ext4_oracle_server_write.rs`), the server program and this crate's own `ext4_from_tree`,
//! which writes base-image's launch volume and every boot disk, mount it writable.
//!
//! The device is read and written as the block capability serves one, in whole 4,096-byte blocks,
//! through [`Sectors`], which asks the device its logical block size once
//! ([`ext4_server::SECTOR_BYTES`] when the device cannot say). [`mount`] mounts read-only with
//! journal replay off, and every write `rsext4` asks for is refused before it reaches the sectors.
//! [`mount_writable`] mounts read-write, replaying the journal, and refuses a device whose sectors
//! do not take writes.
//!
//! This crate is the one place `rsext4` meets `ext4_server`: that crate links no ext4 code. It is
//! `no_std` with `alloc`, so the program that runs it on target links the same adapter the host
//! tools judge. `rsext4` is adopted as the ext4 server's implementation (record#420, ruled
//! 2026-12-04 UTC) through this crate, which is in the `ext4` package; `deny.toml` names it the one
//! wrapper of `rsext4` outside the test harness and fuzz workspaces.
//!
//! Name: provisional, minted 2026-11-26 (UTC) by lane/ext4-fuzz-rotation as the test crate's
//! `volume` module; the crate name is provisional, minted 2026-12-01 (UTC) by
//! lane/190-ext4-server-qemu. calef names crates.

#![no_std]

extern crate alloc;

use alloc::boxed::Box;
use alloc::format;
use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec::Vec;
use core::cell::{Cell, RefCell};

use ext4_server::{
    BlockDevice, DirectoryEntry, ErrorNumber, NodeId, NodeKind, NodeStatus, Removed, Sectors,
    VALUE_TOO_LARGE, Volume, VolumeStatistics,
};
use moho_abi::service_error::Code;
use rsext4::error::Ext4Result;
use rsext4::*;

/// The prefix an attribute's name carries in its namespace, or its whole name for the two
/// access-control lists of POSIX (the Portable Operating System Interface), which have no name of
/// their own.
///
/// Name: provisional, minted 2026-11-26 (UTC) by milestone/190-ext4-server-read-only.
pub fn namespace(attribute_namespace: XattrNamespace) -> String {
    match attribute_namespace {
        XattrNamespace::User => "user.".into(),
        XattrNamespace::Trusted => "trusted.".into(),
        XattrNamespace::Security => "security.".into(),
        XattrNamespace::System => "system.".into(),
        XattrNamespace::PosixAclAccess => "system.posix_acl_access".into(),
        XattrNamespace::PosixAclDefault => "system.posix_acl_default".into(),
        other => format!("{other:?}."),
    }
}

/// **Mount `blocks` read-only, with journal replay off**, as the server's volume, or the error
/// `rsext4` refuses the mount with. `Ext4Error::io` when the device answers its logical block
/// size with an error other than `EINVAL`, or with a size the contract does not allow.
///
/// Name: provisional, minted 2026-11-26 (UTC) by lane/ext4-fuzz-rotation.
pub fn mount<B: BlockDevice>(blocks: B) -> Result<Ext4Volume<B>, Ext4Error> {
    let sectors = Sectors::mount(blocks).map_err(|_| Ext4Error::io())?;
    open(sectors, false, FixedClock)
}

/// **Mount `blocks` read-write**, replaying the journal, as a writable volume: what `rsext4`
/// refuses the mount with, `Ext4Error::io` as [`mount`] answers it, or `Ext4Error::read_only`
/// when the device cannot say its logical block size, since [`Sectors`] then takes no writes.
///
/// Name: provisional, minted 2026-11-28 (UTC) by lane/190-ext4-server-write.
pub fn mount_writable<B: BlockDevice>(blocks: B) -> Result<Ext4Volume<B>, Ext4Error> {
    mount_writable_with_clock(blocks, FixedClock)
}

/// **[`mount_writable`], with the times of every change read from `clock`**: what a server that
/// can read the wall clock mounts with, so an inode it writes, or a `UTIMENS` that asks for now,
/// carries the time it was written.
///
/// Name: provisional, minted 2026-12-08 (UTC) by lane/1131-ext4-server-shipped.
pub fn mount_writable_with_clock<B: BlockDevice, C: WallClock + Clone + Send + 'static>(
    blocks: B,
    clock: C,
) -> Result<Ext4Volume<B>, Ext4Error> {
    let sectors = Sectors::mount(blocks).map_err(|_| Ext4Error::io())?;
    if !sectors.is_writable() {
        return Err(Ext4Error::read_only());
    }
    open(sectors, true, clock)
}

/// How many random bytes [`format()`] takes: sixteen for the filesystem's universally unique
/// identifier (UUID) and sixteen for its directory hash seed, in that order, each made a version 4
/// UUID by `rsext4`.
///
/// Name: provisional, minted 2026-12-08 (UTC) by lane/1131-ext4-formatter.
pub const FORMAT_RANDOM_BYTES: usize = 32;

/// The filesystem block size [`format()`] makes: what `mkfs.ext4` picks for a volume of 512 MiB and
/// over, and the block capability's transfer unit, so one filesystem block is one block `CALL`.
///
/// Name: provisional, minted 2026-12-08 (UTC) by lane/1131-ext4-formatter.
pub const FORMAT_BLOCK_BYTES: u32 = 4096;

/// The on-disk inode size [`format()`] makes: room for the extended attributes the store keeps in
/// the inode.
///
/// Name: provisional, minted 2026-12-08 (UTC) by lane/1131-ext4-formatter.
pub const FORMAT_INODE_BYTES: u16 = 256;

/// **Make an empty ext4 filesystem covering all of `blocks`**, its UUID and directory hash seed
/// taken from `random` ([`FORMAT_RANDOM_BYTES`]), at [`FORMAT_BLOCK_BYTES`] and
/// [`FORMAT_INODE_BYTES`], every time on it [`FIXED_SECONDS`]. The caller draws `random` before
/// calling, so a caller that cannot be given randomness finds out before the first write.
///
/// `Ext4Error::read_only` when the device cannot say its logical block size, since [`Sectors`] then
/// takes no writes; `Ext4Error::io` as [`mount`] answers it; otherwise what `rsext4` refuses the
/// format with. Mount the result with [`mount_writable`] to put a tree in it.
///
/// Name: provisional, minted 2026-12-08 (UTC) by lane/1131-ext4-formatter.
pub fn format<B: BlockDevice>(
    blocks: B,
    random: [u8; FORMAT_RANDOM_BYTES],
) -> Result<(), Ext4Error> {
    format_with_clock(blocks, FixedClock, random)
}

/// **[`format()`], with every time on the volume read from `clock`.**
///
/// Name: provisional, minted 2026-12-25 (UTC) by lane/37-image-identity.
pub fn format_with_clock<B: BlockDevice, C: WallClock + Send + 'static>(
    blocks: B,
    clock: C,
    random: [u8; FORMAT_RANDOM_BYTES],
) -> Result<(), Ext4Error> {
    let sectors = Sectors::mount(blocks).map_err(|_| Ext4Error::io())?;
    if !sectors.is_writable() {
        return Err(Ext4Error::read_only());
    }
    let device = Device {
        sectors: Rc::new(RefCell::new(sectors)),
        writable: true,
        flushes: Rc::new(Cell::new(0)),
    };
    let options = MkfsOptions {
        block_size: FORMAT_BLOCK_BYTES,
        inode_size: FORMAT_INODE_BYTES,
    };
    let mut drawn = Drawn { random, used: 0 };
    rsext4::format_with_entropy(device, ReadClock(clock), &mut drawn, options).map(drop)
}

/// The bytes [`format()`] was given, as `rsext4`'s entropy source: each asked for once, in order, and
/// a request past the end refused rather than answered with a repeat.
struct Drawn {
    random: [u8; FORMAT_RANDOM_BYTES],
    used: usize,
}

impl EntropySource for Drawn {
    fn fill_bytes(&mut self, output: &mut [u8]) -> Ext4Result<()> {
        let end = self.used + output.len();
        let Some(bytes) = self.random.get(self.used..end) else {
            return Err(Ext4Error::unsupported_capability("runtime:entropy"));
        };
        output.copy_from_slice(bytes);
        self.used = end;
        Ok(())
    }
}

fn open<B: BlockDevice, C: WallClock + Clone + Send + 'static>(
    sectors: Sectors<B>,
    writable: bool,
    clock: C,
) -> Result<Ext4Volume<B>, Ext4Error> {
    let flushes = Rc::new(Cell::new(0));
    let device = Device {
        sectors: Rc::new(RefCell::new(sectors)),
        writable,
        flushes: Rc::clone(&flushes),
    };
    let stamps: Box<dyn WallClock> = Box::new(clock.clone());
    let services = MountServices::new(ReadClock(clock), (), NoopObserver);
    let options = if writable {
        MountOptions::read_write()
    } else {
        MountOptions::read_only_no_journal_replay()
    };
    Ext4::mount(device, services, options).map(|file_system| Ext4Volume {
        file_system,
        writable,
        flushes,
        clock: stamps,
    })
}

/// `rsext4`'s device: the sectors the server adapts from the block capability. On a read-only
/// mount every write is refused before it reaches them.
///
/// Name: provisional, minted 2026-11-26 (UTC) by lane/ext4-fuzz-rotation.
pub struct Device<B> {
    /// Shared with every endpoint [`ForkBlockIo::fork_io`] hands out, so that all of them read and
    /// write through one device. Each call borrows it for its own length and no longer.
    sectors: Rc<RefCell<Sectors<B>>>,
    writable: bool,
    /// The block server's count of completed flushes, as the last flush answered it.
    flushes: Rc<Cell<u64>>,
}

impl<B: BlockDevice> BlockIo for Device<B> {
    fn read(&mut self, buffer: &mut [u8], sector: SectorId, count: u32) -> Ext4Result<()> {
        self.sectors
            .borrow_mut()
            .read(sector.raw(), count, buffer)
            .map_err(|_| Ext4Error::io())
    }
    fn write(&mut self, buffer: &[u8], sector: SectorId, count: u32) -> Ext4Result<()> {
        if !self.writable {
            return Err(Ext4Error::read_only());
        }
        self.sectors
            .borrow_mut()
            .write(sector.raw(), count, buffer)
            .map_err(|_| Ext4Error::io())
    }
    fn flush(&mut self) -> Ext4Result<()> {
        if !self.writable {
            return Ok(());
        }
        let count = self
            .sectors
            .borrow_mut()
            .flush()
            .map_err(|_| Ext4Error::io())?;
        self.flushes.set(count);
        Ok(())
    }
    fn geometry(&self) -> DeviceGeometry {
        let sectors = self.sectors.borrow();
        DeviceGeometry::new(sectors.sector_size_bytes(), sectors.sectors())
    }
    fn capabilities(&self) -> DeviceCapabilities {
        DeviceCapabilities {
            read_only: !self.writable,
            flush: self.writable,
            ..DeviceCapabilities::default()
        }
    }
}

impl<B: BlockDevice> ForkBlockIo for Device<B> {
    fn fork_io(&self) -> Ext4Result<Self> {
        Ok(Self {
            sectors: Rc::clone(&self.sectors),
            writable: self.writable,
            flushes: Rc::clone(&self.flushes),
        })
    }
}

/// **The wall clock a writable mount stamps its changes with**: nanoseconds since the Unix epoch,
/// or `None` while the clock is not yet set, when the change gets [`FIXED_SECONDS`] instead.
///
/// Name: provisional, minted 2026-12-08 (UTC) by lane/1131-ext4-server-shipped, after
/// `redoxfs_server::WallClock`, the same reading for the other server.
pub trait WallClock {
    /// The time now, or `None` when it is not known.
    fn wall_nanoseconds(&self) -> Option<u64>;
}

/// The time a change is stamped with when no clock can say: the corpus's own `SOURCE_DATE_EPOCH`,
/// which is also the time the write test harness tells `e2fsck` it is, so no inode reads as written in
/// the future.
///
/// Name: provisional, minted 2026-12-08 (UTC) by lane/1131-ext4-server-shipped.
pub const FIXED_SECONDS: u64 = 1_600_000_000;

/// The clock [`mount`] and [`mount_writable`] are given: always [`FIXED_SECONDS`].
#[derive(Clone)]
struct FixedClock;
impl WallClock for FixedClock {
    fn wall_nanoseconds(&self) -> Option<u64> {
        None
    }
}

/// A [`WallClock`] as `rsext4` reads one.
struct ReadClock<C>(C);
impl<C: WallClock> Clock for ReadClock<C> {
    fn now(&self) -> Ext4Result<Ext4Timestamp> {
        Ok(timestamp(self.0.wall_nanoseconds()))
    }
}

/// The timestamp for a clock's reading: whole seconds and the nanoseconds past them, or
/// [`FIXED_SECONDS`] when the clock could not say.
fn timestamp(reading: Option<u64>) -> Ext4Timestamp {
    match reading {
        Some(nanoseconds) => Ext4Timestamp::new(
            (nanoseconds / 1_000_000_000) as i64,
            (nanoseconds % 1_000_000_000) as u32,
        ),
        None => Ext4Timestamp::new(FIXED_SECONDS as i64, 0),
    }
}

type Mounted<B> = Ext4<Device<B>, MountedServices<(), NoopObserver, ()>>;

/// An `rsext4` mount as the server's [`Volume`].
///
/// Name: provisional, minted 2026-11-26 (UTC) by lane/ext4-fuzz-rotation.
pub struct Ext4Volume<B: BlockDevice> {
    file_system: Mounted<B>,
    writable: bool,
    flushes: Rc<Cell<u64>>,
    /// A copy of the clock `rsext4` stamps changes with, for a `UTIMENS` that asks for now.
    clock: Box<dyn WallClock>,
}

impl<B: BlockDevice> Ext4Volume<B> {
    /// Unmount: on a writable mount, commit the journal and flush, as `rsext4` unmounts.
    ///
    /// Name: provisional, minted 2026-11-28 (UTC) by lane/190-ext4-server-write.
    pub fn unmount(mut self) -> Result<(), Ext4Error> {
        self.file_system.unmount()
    }

    /// **Bound the committed block images the mount holds in memory until their checkpoint**, in
    /// bytes: `rsext4`'s `Ext4::set_pending_checkpoint_bytes_maximum`. Past the bound, the next
    /// change checkpoints every committed transaction first, so a server whose heap is smaller
    /// than the journal is not exhausted by a run of commits. The mount starts at `rsext4`'s
    /// `DEFAULT_PENDING_CHECKPOINT_BYTES_MAXIMUM`.
    ///
    /// Name: provisional, minted 2026-12-08 (UTC) by lane/1131-ext4-cut-over, `rsext4`'s own.
    pub fn set_pending_checkpoint_bytes_maximum(&mut self, bytes: usize) {
        self.file_system.set_pending_checkpoint_bytes_maximum(bytes);
    }

    /// The bound [`Ext4Volume::set_pending_checkpoint_bytes_maximum`] set, in bytes.
    ///
    /// Name: provisional, minted 2026-12-08 (UTC) by lane/1131-ext4-cut-over, `rsext4`'s own.
    pub fn pending_checkpoint_bytes_maximum(&self) -> usize {
        self.file_system.pending_checkpoint_bytes_maximum()
    }
}

/// `ENOSPC`: the volume has no free block or inode for the change.
const NO_SPACE: ErrorNumber = Code::StorageFull;
/// `EMLINK`: the node holds as many links as ext4 allows. The services' table has no code of its own
/// for it, so it answers [`Code::Unsupported`]; provisional (maintainer ruling 2026-12-07 UTC, a
/// two-way door), and no verb of the protocol makes a link today.
const TOO_MANY_LINKS: ErrorNumber = Code::Unsupported;
/// `ENOTEMPTY`: the directory still names something.
const NOT_EMPTY: ErrorNumber = Code::DirectoryNotEmpty;
/// `EOPNOTSUPP`: an attribute name in no namespace ext4 stores.
const NOT_SUPPORTED: ErrorNumber = Code::Unsupported;

/// The mode bits a created file gets: no client names any, and these are what a umask of 022
/// leaves of 0666.
const FILE_PERMISSIONS: u16 = 0o644;
/// The mode bits a created directory gets, by the same umask from 0777.
const DIRECTORY_PERMISSIONS: u16 = 0o755;
/// The owner, group and umask a change is made as: root, and no mask beyond the bits above.
const CONTEXT: MutationContext = MutationContext::new(0, 0, 0, 0);

/// The code a client sees for an `rsext4` error: the ones the contract tells apart, and `InputOutputError`
/// for every other, corruption and checksum failures included.
///
/// Name: provisional, minted 2026-12-08 (UTC) by lane/1131-ext4-formatter, when the formatter
/// came to report a format's or a mount's error the way the server reports a request's.
pub fn error_number(error: Ext4Error) -> ErrorNumber {
    match error.kind() {
        Ext4ErrorKind::NotFound => Code::NotFound,
        Ext4ErrorKind::NotDirectory => Code::NotADirectory,
        Ext4ErrorKind::IsDirectory => Code::IsADirectory,
        Ext4ErrorKind::AlreadyExists => ext4_server::ALREADY_EXISTS,
        Ext4ErrorKind::NoSpace => NO_SPACE,
        Ext4ErrorKind::NotEmpty => NOT_EMPTY,
        Ext4ErrorKind::TooManyLinks => TOO_MANY_LINKS,
        Ext4ErrorKind::FileTooLarge => ext4_server::FILE_TOO_LARGE,
        Ext4ErrorKind::ReadOnly => Code::ReadOnlyFilesystem,
        _ => ext4_server::INPUT_OUTPUT_ERROR,
    }
}

/// Whether `error` is `rsext4` refusing to seal a journal commit because the volume has no journal.
/// The context tells it from every other missing capability, a device that cannot be forked
/// included.
fn has_no_journal(error: &Ext4Error) -> bool {
    matches!(
        error.context(),
        Some(ErrorContext::Capability {
            name: "jbd2:detached_without_journal"
        })
    )
}

fn kind_of(file_type: DirectoryEntryType) -> NodeKind {
    match file_type {
        DirectoryEntryType::Directory => NodeKind::Directory,
        DirectoryEntryType::RegularFile => NodeKind::RegularFile,
        DirectoryEntryType::Symlink => NodeKind::SymbolicLink,
        _ => NodeKind::Special,
    }
}

fn removed(outcome: UnlinkOutcome) -> Removed {
    Removed {
        node: u64::from(outcome.inode.raw()),
        last_link: outcome.requires_reap(),
    }
}

fn inode_number(node: NodeId) -> Result<InodeNumber, ErrorNumber> {
    InodeNumber::from_u64(node).map_err(error_number)
}

impl<B: BlockDevice> Ext4Volume<B> {
    /// The namespace and the name within it of a full attribute name, as `rsext4` stores it.
    fn split_attribute(name: &[u8]) -> Option<(XattrNamespace, &[u8])> {
        let spaces = [
            XattrNamespace::PosixAclAccess,
            XattrNamespace::PosixAclDefault,
            XattrNamespace::User,
            XattrNamespace::Trusted,
            XattrNamespace::Security,
            XattrNamespace::System,
        ];
        spaces.into_iter().find_map(|space| {
            let prefix = namespace(space);
            let rest = name.strip_prefix(prefix.as_bytes())?;
            let whole = !prefix.ends_with('.');
            (whole == rest.is_empty()).then_some((space, rest))
        })
    }
}

impl<B: BlockDevice> Volume for Ext4Volume<B> {
    fn root(&self) -> NodeId {
        u64::from(self.file_system.root_inode().raw())
    }

    fn lookup(
        &mut self,
        directory: NodeId,
        name: &[u8],
    ) -> Result<Option<(NodeId, NodeKind)>, ErrorNumber> {
        let name = FileName::new(name).map_err(|_| Code::InvalidInput)?;
        let found = self
            .file_system
            .lookup_child(inode_number(directory)?, name)
            .map_err(error_number)?;
        Ok(found.map(|information| {
            (
                u64::from(information.number.raw()),
                kind_of(information.file_type()),
            )
        }))
    }

    fn list(&mut self, directory: NodeId) -> Result<Vec<DirectoryEntry>, ErrorNumber> {
        let directory = inode_number(directory)?;
        let mut entries = Vec::new();
        let mut cursor = DirectoryCursor::Start;
        loop {
            let batch = self
                .file_system
                .read_directory(directory, cursor, 256)
                .map_err(error_number)?;
            let Some(last) = batch.last() else { break };
            cursor = last.next_cursor;
            for entry in batch {
                let kind = match entry.file_type {
                    DirectoryEntryType::Unknown => kind_of(
                        self.file_system
                            .inode(entry.inode)
                            .map_err(error_number)?
                            .file_type(),
                    ),
                    known => kind_of(known),
                };
                entries.push(DirectoryEntry {
                    name: entry.name,
                    node: u64::from(entry.inode.raw()),
                    kind,
                });
            }
            if cursor == DirectoryCursor::End {
                break;
            }
        }
        Ok(entries)
    }

    fn status(&mut self, node: NodeId) -> Result<NodeStatus, ErrorNumber> {
        let information = self
            .file_system
            .inode(inode_number(node)?)
            .map_err(error_number)?;
        Ok(NodeStatus {
            kind: kind_of(information.file_type()),
            size_bytes: information.size,
            modification_seconds: information.mtime.sec,
        })
    }

    fn read(&mut self, node: NodeId, offset: u64, out: &mut [u8]) -> Result<usize, ErrorNumber> {
        self.file_system
            .read_inode(inode_number(node)?, offset, out)
            .map_err(error_number)
    }

    fn extended_attribute_names(&mut self, node: NodeId) -> Result<Vec<Vec<u8>>, ErrorNumber> {
        let names = self
            .file_system
            .list_xattrs(inode_number(node)?)
            .map_err(error_number)?;
        Ok(names
            .into_iter()
            .map(|n| [namespace(n.namespace).into_bytes(), n.name].concat())
            .collect())
    }

    fn extended_attribute(
        &mut self,
        node: NodeId,
        name: &[u8],
    ) -> Result<Option<Vec<u8>>, ErrorNumber> {
        if !self
            .extended_attribute_names(node)?
            .iter()
            .any(|n| n == name)
        {
            return Ok(None);
        }
        let Some((space, within)) = Self::split_attribute(name) else {
            return Ok(None);
        };
        self.file_system
            .get_xattr(inode_number(node)?, space, within)
            .map(Some)
            .map_err(error_number)
    }

    fn statistics(&mut self) -> VolumeStatistics {
        let s = self.file_system.statfs();
        VolumeStatistics {
            block_size_bytes: s.block_size,
            total_blocks: s.total_blocks,
            free_blocks: s.free_blocks,
        }
    }

    fn is_writable(&self) -> bool {
        self.writable
    }

    fn create_file(&mut self, directory: NodeId, name: &[u8]) -> Result<NodeId, ErrorNumber> {
        let name = FileName::new(name).map_err(|_| Code::InvalidInput)?;
        let permissions = FilePermissions::new(FILE_PERMISSIONS).map_err(error_number)?;
        let information = self
            .file_system
            .create_regular_file(CONTEXT, inode_number(directory)?, name, permissions)
            .map_err(error_number)?;
        Ok(u64::from(information.number.raw()))
    }

    fn create_directory(&mut self, directory: NodeId, name: &[u8]) -> Result<NodeId, ErrorNumber> {
        let name = FileName::new(name).map_err(|_| Code::InvalidInput)?;
        let permissions = FilePermissions::new(DIRECTORY_PERMISSIONS).map_err(error_number)?;
        let information = self
            .file_system
            .create_directory(CONTEXT, inode_number(directory)?, name, permissions)
            .map_err(error_number)?;
        Ok(u64::from(information.number.raw()))
    }

    fn create_symbolic_link(
        &mut self,
        directory: NodeId,
        name: &[u8],
        target: &[u8],
    ) -> Result<NodeId, ErrorNumber> {
        let name = FileName::new(name).map_err(|_| Code::InvalidInput)?;
        let information = self
            .file_system
            .create_symlink(CONTEXT, inode_number(directory)?, name, target)
            .map_err(error_number)?;
        Ok(u64::from(information.number.raw()))
    }

    fn write(&mut self, node: NodeId, offset: u64, data: &[u8]) -> Result<usize, ErrorNumber> {
        self.file_system
            .write_inode(inode_number(node)?, offset, data)
            .map_err(error_number)?;
        Ok(data.len())
    }

    fn set_len(&mut self, node: NodeId, size: u64) -> Result<(), ErrorNumber> {
        self.file_system
            .truncate_inode(inode_number(node)?, size)
            .map_err(error_number)
    }

    fn rename(
        &mut self,
        from_directory: NodeId,
        from_name: &[u8],
        to_directory: NodeId,
        to_name: &[u8],
    ) -> Result<Option<Removed>, ErrorNumber> {
        let from_name = FileName::new(from_name).map_err(|_| Code::InvalidInput)?;
        let to_name = FileName::new(to_name).map_err(|_| Code::InvalidInput)?;
        let outcome = self
            .file_system
            .rename(
                inode_number(from_directory)?,
                from_name,
                inode_number(to_directory)?,
                to_name,
                RenameOptions::REPLACE,
            )
            .map_err(error_number)?;
        Ok(outcome.replaced.map(removed))
    }

    fn remove_file(&mut self, directory: NodeId, name: &[u8]) -> Result<Removed, ErrorNumber> {
        let name = FileName::new(name).map_err(|_| Code::InvalidInput)?;
        self.file_system
            .unlink(inode_number(directory)?, name)
            .map(removed)
            .map_err(error_number)
    }

    fn remove_directory(&mut self, directory: NodeId, name: &[u8]) -> Result<Removed, ErrorNumber> {
        let name = FileName::new(name).map_err(|_| Code::InvalidInput)?;
        self.file_system
            .remove_empty_directory(inode_number(directory)?, name)
            .map(removed)
            .map_err(error_number)
    }

    fn release(&mut self, node: NodeId) -> Result<(), ErrorNumber> {
        self.file_system
            .reap_unlinked_inode(inode_number(node)?)
            .map_err(error_number)
    }

    fn set_extended_attribute(
        &mut self,
        node: NodeId,
        name: &[u8],
        value: &[u8],
    ) -> Result<(), ErrorNumber> {
        let (space, within) = Self::split_attribute(name).ok_or(NOT_SUPPORTED)?;
        self.file_system
            .set_xattr(
                inode_number(node)?,
                space,
                within,
                value,
                XattrSetMode::Upsert,
            )
            .map_err(error_number)
    }

    fn remove_extended_attribute(
        &mut self,
        node: NodeId,
        name: &[u8],
    ) -> Result<bool, ErrorNumber> {
        if !self
            .extended_attribute_names(node)?
            .iter()
            .any(|n| n == name)
        {
            return Ok(false);
        }
        let (space, within) = Self::split_attribute(name).ok_or(NOT_SUPPORTED)?;
        self.file_system
            .remove_xattr(inode_number(node)?, space, within)
            .map_err(error_number)?;
        Ok(true)
    }

    fn set_modified(&mut self, node: NodeId, seconds: Option<u64>) -> Result<(), ErrorNumber> {
        let time = match seconds {
            None => timestamp(self.clock.wall_nanoseconds()),
            Some(s) => Ext4Timestamp::new(i64::try_from(s).map_err(|_| VALUE_TOO_LARGE)?, 0),
        };
        let update = InodeMetadataUpdate {
            mtime: Some(time),
            ..InodeMetadataUpdate::default()
        };
        self.file_system
            .update_inode_metadata(inode_number(node)?, update)
            .map(|_| ())
            .map_err(|e| match e.kind() {
                Ext4ErrorKind::Overflow | Ext4ErrorKind::InvalidInput => VALUE_TOO_LARGE,
                _ => error_number(e),
            })
    }

    fn sync(&mut self) -> Result<u64, ErrorNumber> {
        self.file_system.sync().map_err(error_number)?;
        Ok(self.flushes.get())
    }

    fn checkpoint(&mut self) -> Result<u64, ErrorNumber> {
        // Committed here first, so that a volume without a journal is durable before it is refused
        // below, and so that the seal below finds no change left to reserve journal space for.
        self.file_system.sync().map_err(error_number)?;
        match self.file_system.prepare_sync_for_checkpoint() {
            Ok(commit) => self
                .file_system
                .finish_sync(&mut commit.execute())
                .map_err(error_number)?,
            Err(error) if has_no_journal(&error) => return Ok(self.flushes.get()),
            Err(error) => return Err(error_number(error)),
        }
        let checkpoint = self
            .file_system
            .prepare_writeback_checkpoint()
            .map_err(error_number)?;
        self.file_system
            .finish_sync(&mut checkpoint.execute())
            .map_err(error_number)?;
        Ok(self.flushes.get())
    }
}

#[cfg(test)]
mod tests {
    extern crate std;

    use alloc::vec;
    use core::cell::RefCell;

    use moho_abi::block::BLOCK_BYTES;

    use super::*;

    /// A disk in memory, shared between a format and the mounts after it.
    #[derive(Clone)]
    struct Memory {
        bytes: Rc<RefCell<Vec<u8>>>,
        /// What `logical_block_size_bytes` answers; `None` for a device that cannot say.
        sector_size_bytes: Option<u32>,
        /// How many flushes the disk has done, shared by its clones.
        flushes: Rc<Cell<u64>>,
    }

    impl Memory {
        fn new(blocks: usize, sector_size_bytes: Option<u32>) -> Self {
            Self {
                bytes: Rc::new(RefCell::new(vec![0; blocks * BLOCK_BYTES])),
                sector_size_bytes,
                flushes: Rc::new(Cell::new(0)),
            }
        }
    }

    impl BlockDevice for Memory {
        fn read_block(
            &mut self,
            index: u64,
            out: &mut [u8; BLOCK_BYTES],
        ) -> Result<(), ErrorNumber> {
            let at = index as usize * BLOCK_BYTES;
            out.copy_from_slice(&self.bytes.borrow()[at..at + BLOCK_BYTES]);
            Ok(())
        }
        fn size_bytes(&self) -> u64 {
            self.bytes.borrow().len() as u64
        }
        fn write_block(&mut self, index: u64, data: &[u8; BLOCK_BYTES]) -> Result<(), ErrorNumber> {
            let at = index as usize * BLOCK_BYTES;
            self.bytes.borrow_mut()[at..at + BLOCK_BYTES].copy_from_slice(data);
            Ok(())
        }
        fn flush(&mut self) -> Result<u64, ErrorNumber> {
            self.flushes.set(self.flushes.get() + 1);
            Ok(self.flushes.get())
        }
        fn logical_block_size_bytes(&mut self) -> Result<u32, ErrorNumber> {
            self.sector_size_bytes.ok_or(Code::InvalidInput)
        }
    }

    /// 32 MiB: past the size `rsext4` needs for a journal.
    const BLOCKS: usize = 8192;

    #[test]
    fn a_formatted_device_mounts_and_keeps_a_file_across_mounts() {
        let disk = Memory::new(BLOCKS, Some(512));
        format(disk.clone(), [0x5a; FORMAT_RANDOM_BYTES]).expect("format");

        let mut volume = mount_writable(disk.clone()).expect("mount the new filesystem writable");
        let root = volume.root();
        let file = volume.create_file(root, b"made").expect("create");
        assert_eq!(volume.write(file, 0, b"hello"), Ok(5));
        volume.unmount().expect("unmount");

        let mut volume = mount(disk).expect("mount it again, read-only");
        let root = volume.root();
        let (node, kind) = volume
            .lookup(root, b"made")
            .expect("lookup")
            .expect("present");
        assert_eq!(kind, NodeKind::RegularFile);
        let mut back = [0u8; 8];
        assert_eq!(volume.read(node, 0, &mut back), Ok(5));
        assert_eq!(&back[..5], b"hello");
    }

    /// The bound starts at `rsext4`'s default and is the one set after, so the server's small
    /// bound reaches the mount.
    #[test]
    #[cfg_attr(
        miri,
        ignore = "formats 32 MiB again; the other mount tests cover that under Miri"
    )]
    fn the_pending_checkpoint_bound_reaches_the_mount() {
        let disk = Memory::new(BLOCKS, Some(512));
        format(disk.clone(), [0x5a; FORMAT_RANDOM_BYTES]).expect("format");
        let mut volume = mount_writable(disk).expect("mount");
        assert_eq!(
            volume.pending_checkpoint_bytes_maximum(),
            rsext4::DEFAULT_PENDING_CHECKPOINT_BYTES_MAXIMUM
        );
        volume.set_pending_checkpoint_bytes_maximum(12_288);
        assert_eq!(volume.pending_checkpoint_bytes_maximum(), 12_288);
        let root = volume.root();
        let file = volume
            .create_file(root, b"after")
            .expect("create past the bound");
        assert_eq!(volume.write(file, 0, b"kept"), Ok(4));
        volume.unmount().expect("unmount");
    }

    /// The superblock (byte 1024) carries the UUID at 0x68 and the hash seed at 0xEC: the given
    /// bytes, in that order, each with only the version and variant bits changed.
    #[test]
    fn the_identifier_and_hash_seed_are_the_bytes_given_marked_version_4() {
        let disk = Memory::new(BLOCKS, Some(512));
        let mut random = [0u8; FORMAT_RANDOM_BYTES];
        for (i, b) in random.iter_mut().enumerate() {
            *b = i as u8 | 0xf0;
        }
        format(disk.clone(), random).expect("format");
        let bytes = disk.bytes.borrow();
        let super_block = &bytes[1024..2048];
        for (field, given) in [(0x68, &random[..16]), (0xec, &random[16..])] {
            let mut want = [0u8; 16];
            want.copy_from_slice(given);
            want[6] = (want[6] & 0x0f) | 0x40;
            want[8] = (want[8] & 0x3f) | 0x80;
            assert_eq!(
                &super_block[field..field + 16],
                &want[..],
                "field at {field:#x}"
            );
        }
    }

    #[test]
    fn a_device_that_cannot_say_its_sector_size_is_refused_before_a_write() {
        let disk = Memory::new(BLOCKS, None);
        let refused = format(disk.clone(), [1; FORMAT_RANDOM_BYTES]).expect_err("refused");
        assert_eq!(refused.kind(), Ext4ErrorKind::ReadOnly);
        assert!(
            *disk.bytes.borrow() == vec![0; BLOCKS * BLOCK_BYTES],
            "nothing was written"
        );
    }

    #[derive(Clone)]
    struct Stopped(Option<u64>);

    impl WallClock for Stopped {
        fn wall_nanoseconds(&self) -> Option<u64> {
            self.0
        }
    }

    /// Every time the format writes is read from the clock it is given, seen on `lost+found`.
    #[test]
    #[cfg_attr(
        miri,
        ignore = "formats 32 MiB again; the other mount tests cover that under Miri"
    )]
    fn a_format_with_a_clock_is_dated_by_it() {
        let disk = Memory::new(BLOCKS, Some(512));
        let clock = Stopped(Some(1_765_000_000_123_456_789));
        format_with_clock(disk.clone(), clock, [0x5a; FORMAT_RANDOM_BYTES]).expect("format");
        let mut volume = mount(disk).expect("mount");
        let root = volume.root();
        let (node, _) = volume
            .lookup(root, b"lost+found")
            .expect("lookup")
            .expect("present");
        assert_eq!(
            volume.status(node).map(|s| s.modification_seconds),
            Ok(1_765_000_000)
        );
    }

    #[test]
    fn namespace_prefixes_all_namespaces() {
        use rsext4::XattrNamespace::*;
        assert_eq!(namespace(User), "user.");
        assert_eq!(namespace(Trusted), "trusted.");
        assert_eq!(namespace(Security), "security.");
        assert_eq!(namespace(System), "system.");
        assert_eq!(namespace(PosixAclAccess), "system.posix_acl_access");
        assert_eq!(namespace(PosixAclDefault), "system.posix_acl_default");
        assert_eq!(namespace(Other(99)), "Other(99).");
        assert_eq!(namespace(Lustre), "Lustre.");
        assert_eq!(namespace(RichAcl), "RichAcl.");
        assert_eq!(namespace(Encryption), "Encryption.");
        assert_eq!(namespace(Hurd), "Hurd.");
    }

    #[test]
    fn error_number_maps_every_known_kind() {
        use rsext4::Ext4ErrorKind::*;
        let cases = [
            (NotFound, Code::NotFound),
            (NotDirectory, Code::NotADirectory),
            (IsDirectory, Code::IsADirectory),
            (AlreadyExists, ext4_server::ALREADY_EXISTS),
            (NoSpace, NO_SPACE),
            (NotEmpty, NOT_EMPTY),
            (TooManyLinks, TOO_MANY_LINKS),
            (FileTooLarge, ext4_server::FILE_TOO_LARGE),
            (ReadOnly, Code::ReadOnlyFilesystem),
            (Corrupted, ext4_server::INPUT_OUTPUT_ERROR),
        ];
        for (kind, code) in cases {
            assert_eq!(error_number(Ext4Error::new(kind)), code);
        }
    }

    #[test]
    fn split_attribute_handles_every_prefix() {
        assert_eq!(
            Ext4Volume::<Memory>::split_attribute(b"user.name"),
            Some((XattrNamespace::User, &b"name"[..]))
        );
        assert_eq!(
            Ext4Volume::<Memory>::split_attribute(b"trusted.key"),
            Some((XattrNamespace::Trusted, &b"key"[..]))
        );
        assert_eq!(
            Ext4Volume::<Memory>::split_attribute(b"security.selinux"),
            Some((XattrNamespace::Security, &b"selinux"[..]))
        );
        assert_eq!(
            Ext4Volume::<Memory>::split_attribute(b"system.posix_acl_access"),
            Some((XattrNamespace::PosixAclAccess, &b""[..]))
        );
        assert_eq!(
            Ext4Volume::<Memory>::split_attribute(b"system.posix_acl_default"),
            Some((XattrNamespace::PosixAclDefault, &b""[..]))
        );
        assert_eq!(
            Ext4Volume::<Memory>::split_attribute(b"system.foo"),
            Some((XattrNamespace::System, &b"foo"[..]))
        );
        assert_eq!(
            Ext4Volume::<Memory>::split_attribute(b"system.posix_acl_access.extra"),
            Some((XattrNamespace::System, &b"posix_acl_access.extra"[..]))
        );
        assert_eq!(Ext4Volume::<Memory>::split_attribute(b"other.name"), None);
    }

    fn writable_volume() -> Ext4Volume<Memory> {
        writable_disk_and_volume().1
    }

    /// A writable volume and a clone of its disk, for a test that reads what reached it.
    fn writable_disk_and_volume() -> (Memory, Ext4Volume<Memory>) {
        let disk = Memory::new(BLOCKS, Some(512));
        format(disk.clone(), [0x5a; FORMAT_RANDOM_BYTES]).expect("format");
        let clock = Stopped(Some(1_765_000_000_123_456_789));
        let volume = mount_writable_with_clock(disk.clone(), clock).expect("mount");
        (disk, volume)
    }

    /// `s_start` of the journal's superblock on `disk`: the first block of the log to replay, or 0
    /// when there is nothing to replay. `None` when the disk holds no journal superblock, which
    /// opens with the magic number and block type 4 (a version 2 superblock), all big-endian.
    fn journal_start(disk: &Memory) -> Option<u32> {
        let bytes = disk.bytes.borrow();
        let word = |at: usize| {
            let mut word = [0u8; 4];
            word.copy_from_slice(&bytes[at..at + 4]);
            u32::from_be_bytes(word)
        };
        (0..bytes.len())
            .step_by(BLOCK_BYTES)
            .find(|&at| word(at) == 0xC03B_3998 && word(at + 4) == 4)
            .map(|at| word(at + 0x1C))
    }

    #[test]
    #[cfg_attr(
        miri,
        ignore = "formats 32 MiB again; the other mount tests cover that under Miri"
    )]
    fn a_checkpoint_leaves_no_journal_to_replay_until_the_next_change() {
        let (disk, mut volume) = writable_disk_and_volume();
        let root = volume.root();
        volume.create_file(root, b"before").expect("create");
        volume.sync().expect("sync");
        assert!(journal_start(&disk).is_some_and(|start| start != 0));

        let flushes = volume.checkpoint().expect("checkpoint");
        assert!(flushes > 1);
        assert_eq!(flushes, disk.flushes.get());
        assert_eq!(journal_start(&disk), Some(0));

        volume.create_file(root, b"after").expect("create");
        volume.sync().expect("sync");
        assert!(journal_start(&disk).is_some_and(|start| start != 0));
    }

    /// `rsext4` formats no volume without a journal, so this takes the journal away from one it
    /// formatted: `has_journal` (0x4 of `s_feature_compat`) and `s_journal_inum` are cleared, and
    /// the superblock's Castagnoli checksum is made to match. ext4 stores it without the final
    /// inversion.
    #[test]
    #[cfg_attr(
        miri,
        ignore = "formats 32 MiB again; the other mount tests cover that under Miri"
    )]
    fn a_checkpoint_of_a_volume_without_a_journal_is_a_sync() {
        let disk = Memory::new(BLOCKS, Some(512));
        format(disk.clone(), [0x5a; FORMAT_RANDOM_BYTES]).expect("format");
        {
            let mut bytes = disk.bytes.borrow_mut();
            let superblock = &mut bytes[1024..2048];
            assert_eq!(superblock[0x5C] & 0x4, 0x4);
            superblock[0x5C] &= !0x4;
            superblock[0xE0..0xE4].fill(0);
            let checksum = superblock[..0x3FC].iter().fold(u32::MAX, |crc, &byte| {
                (0..8).fold(crc ^ u32::from(byte), |crc, _| {
                    (crc >> 1) ^ (0x82F6_3B78 * (crc & 1))
                })
            });
            superblock[0x3FC..].copy_from_slice(&checksum.to_le_bytes());
        }
        let mut volume = mount_writable(disk.clone()).expect("mount");
        let root = volume.root();
        volume.create_file(root, b"kept").expect("create");
        let before = disk.flushes.get();
        let flushes = volume.checkpoint().expect("checkpoint");
        assert!(flushes > before);
        assert_eq!(flushes, disk.flushes.get());

        drop(volume);
        let mut again = mount(disk).expect("mount again");
        assert!(again.lookup(root, b"kept").is_ok());
    }

    /// The deletion is left to the next writable mount, which finds the file on the orphan list.
    #[test]
    #[cfg_attr(
        miri,
        ignore = "formats 32 MiB again; the other mount tests cover that under Miri"
    )]
    fn a_checkpoint_over_an_open_deleted_file_empties_the_journal_and_keeps_the_file_open() {
        let (disk, mut volume) = writable_disk_and_volume();
        let root = volume.root();
        let file = volume.create_file(root, b"gone").expect("create");
        assert_eq!(volume.write(file, 0, b"open"), Ok(4));
        let while_open = volume.statistics().free_blocks;
        let removed = volume.remove_file(root, b"gone").expect("unlink");
        assert!(removed.last_link);

        volume.checkpoint().expect("checkpoint");
        assert_eq!(journal_start(&disk), Some(0));
        let mut back = [0u8; 4];
        assert_eq!(volume.read(file, 0, &mut back), Ok(4));
        assert_eq!(&back, b"open");
        drop(volume);

        let mut volume = mount_writable(disk).expect("mount again");
        assert_eq!(volume.statistics().free_blocks, while_open + 1);
    }

    /// `rsext4` cannot format a volume without a journal, so `ext4_oracle`'s
    /// `tests/sync_only_checkpoint.rs` proves on one that this is the error it answers.
    #[test]
    fn only_the_missing_journal_is_read_as_a_volume_without_one() {
        let capability = Ext4Error::unsupported_capability;
        assert!(has_no_journal(&capability("jbd2:detached_without_journal")));
        assert!(!has_no_journal(&capability("runtime:entropy")));
        assert!(!has_no_journal(&Ext4Error::io()));
    }

    #[test]
    fn a_writable_volume_serves_file_and_directory_verbs() {
        let mut volume = writable_volume();
        assert!(volume.is_writable());
        let root = volume.root();
        let statistics = volume.statistics();
        assert_eq!(statistics.block_size_bytes, u64::from(FORMAT_BLOCK_BYTES));
        assert!(statistics.total_blocks > 0);

        let directory = volume.create_directory(root, b"dir").expect("mkdir");
        let file = volume.create_file(directory, b"file").expect("create");
        assert_eq!(volume.write(file, 0, b"hello"), Ok(5));
        let mut back = [0u8; 8];
        assert_eq!(volume.read(file, 0, &mut back), Ok(5));
        assert_eq!(&back[..5], b"hello");
        assert_eq!(
            volume.status(file).map(|s| (s.kind, s.size_bytes)),
            Ok((NodeKind::RegularFile, 5))
        );
        assert_eq!(volume.set_len(file, 3), Ok(()));
        assert_eq!(volume.status(file).map(|s| s.size_bytes), Ok(3));
        let flushes = volume.sync().expect("sync");
        assert!(flushes > 1);
        assert_eq!(flushes, volume.flushes.get());

        let link = volume
            .create_symbolic_link(directory, b"link", b"file")
            .expect("symlink");
        assert_eq!(
            volume.lookup(directory, b"link"),
            Ok(Some((link, NodeKind::SymbolicLink)))
        );
        let entries = volume.list(directory).expect("list");
        let names: Vec<Vec<u8>> = entries.into_iter().map(|e| e.name).collect();
        assert!(names.iter().any(|n| n == b"file"));
        assert!(names.iter().any(|n| n == b"link"));
        assert_eq!(volume.lookup(directory, b"missing").expect("lookup"), None);
        assert_eq!(
            volume.lookup(directory, b"file"),
            Ok(Some((file, NodeKind::RegularFile)))
        );
    }

    #[test]
    fn a_writable_volume_serves_attributes_times_and_removals() {
        let mut volume = writable_volume();
        let root = volume.root();
        let directory = volume.create_directory(root, b"dir").expect("mkdir");
        let file = volume.create_file(directory, b"file").expect("create");
        let link = volume
            .create_symbolic_link(directory, b"link", b"file")
            .expect("symlink");

        assert_eq!(
            volume.set_extended_attribute(file, b"user.answer", b"42"),
            Ok(())
        );
        assert_eq!(
            volume.set_extended_attribute(file, b"trusted.key", b"value"),
            Ok(())
        );
        let names = volume.extended_attribute_names(file).expect("names");
        assert!(names.contains(&b"user.answer".to_vec()));
        assert!(names.contains(&b"trusted.key".to_vec()));
        assert_eq!(
            volume.extended_attribute(file, b"user.answer"),
            Ok(Some(b"42".to_vec()))
        );
        assert_eq!(volume.extended_attribute(file, b"user.missing"), Ok(None));
        assert_eq!(
            volume.set_extended_attribute(file, b"bogus.name", b"x"),
            Err(NOT_SUPPORTED)
        );
        assert_eq!(
            volume.remove_extended_attribute(file, b"user.answer"),
            Ok(true)
        );
        assert_eq!(
            volume.remove_extended_attribute(file, b"user.answer"),
            Ok(false)
        );

        assert_eq!(volume.set_modified(file, Some(42)), Ok(()));
        assert_eq!(volume.status(file).map(|s| s.modification_seconds), Ok(42));
        assert_eq!(volume.set_modified(file, None), Ok(()));
        assert_eq!(
            volume.status(file).map(|s| s.modification_seconds),
            Ok(1_765_000_000)
        );

        assert_eq!(
            volume.rename(directory, b"file", directory, b"renamed"),
            Ok(None)
        );
        assert_eq!(
            volume.rename(directory, b"link", directory, b"renamed"),
            Ok(Some(Removed {
                node: file,
                last_link: true
            }))
        );
        assert_eq!(
            volume.lookup(directory, b"renamed"),
            Ok(Some((link, NodeKind::SymbolicLink)))
        );
        let removed = volume.remove_file(directory, b"renamed").expect("unlink");
        assert_eq!(removed.node, link);
        assert_eq!(volume.release(link), Ok(()));
        assert_eq!(volume.release(file), Ok(()));
        assert!(volume.remove_directory(directory, b"empty").is_err());
        let empty = volume.create_directory(directory, b"empty").expect("mkdir");
        let removed = volume.remove_directory(directory, b"empty").expect("rmdir");
        assert_eq!(removed.node, empty);
        assert_eq!(volume.release(empty), Ok(()));
        assert_eq!(volume.lookup(directory, b"empty"), Ok(None));
        assert_eq!(volume.create_file(directory, b""), Err(Code::InvalidInput));
        assert_eq!(
            volume.status(u64::MAX),
            Err(ext4_server::INPUT_OUTPUT_ERROR)
        );
        assert_eq!(
            volume.lookup(u64::MAX, b"x"),
            Err(ext4_server::INPUT_OUTPUT_ERROR)
        );
        volume.unmount().expect("unmount");
    }

    #[test]
    #[cfg_attr(
        miri,
        ignore = "formats 32 MiB again; the other mount tests cover that under Miri"
    )]
    fn a_read_only_mount_refuses_mutation_and_uses_the_fixed_clock() {
        let disk = Memory::new(BLOCKS, Some(512));
        format(disk.clone(), [0x5a; FORMAT_RANDOM_BYTES]).expect("format");
        let mut writable = mount_writable(disk.clone()).expect("mount writable");
        let root = writable.root();
        let file = writable.create_file(root, b"file").expect("create");
        writable.unmount().expect("unmount");

        let mut volume = mount(disk).expect("mount read-only");
        assert!(!volume.is_writable());
        let root = volume.root();
        assert_eq!(
            volume.lookup(root, b"file"),
            Ok(Some((file, NodeKind::RegularFile)))
        );
        assert_eq!(volume.write(file, 0, b"x"), Err(Code::ReadOnlyFilesystem));
        assert_eq!(volume.sync(), Ok(0));
        assert_eq!(volume.checkpoint(), Err(Code::ReadOnlyFilesystem));
        assert_eq!(
            volume.set_modified(file, None),
            Err(Code::ReadOnlyFilesystem)
        );
    }

    #[test]
    fn a_bad_sector_size_is_an_io_error_and_an_unknown_size_is_read_only() {
        #[derive(Clone)]
        struct Bad {
            bytes: Rc<RefCell<Vec<u8>>>,
        }
        impl BlockDevice for Bad {
            fn read_block(
                &mut self,
                index: u64,
                out: &mut [u8; BLOCK_BYTES],
            ) -> Result<(), ErrorNumber> {
                let at = index as usize * BLOCK_BYTES;
                out.copy_from_slice(&self.bytes.borrow()[at..at + BLOCK_BYTES]);
                Ok(())
            }
            fn size_bytes(&self) -> u64 {
                self.bytes.borrow().len() as u64
            }
            fn write_block(
                &mut self,
                index: u64,
                data: &[u8; BLOCK_BYTES],
            ) -> Result<(), ErrorNumber> {
                let at = index as usize * BLOCK_BYTES;
                self.bytes.borrow_mut()[at..at + BLOCK_BYTES].copy_from_slice(data);
                Ok(())
            }
            fn logical_block_size_bytes(&mut self) -> Result<u32, ErrorNumber> {
                Err(Code::InputOutputError)
            }
        }
        let bad = Bad {
            bytes: Rc::new(RefCell::new(vec![0; BLOCKS * BLOCK_BYTES])),
        };
        assert_eq!(
            mount(bad.clone()).err().map(|e| e.kind()),
            Some(Ext4ErrorKind::Io)
        );
        assert_eq!(
            mount_writable(bad.clone()).err().map(|e| e.kind()),
            Some(Ext4ErrorKind::Io)
        );
        assert_eq!(
            format(bad, [0; FORMAT_RANDOM_BYTES])
                .err()
                .map(|e| e.kind()),
            Some(Ext4ErrorKind::Io)
        );
        let disk = Memory::new(BLOCKS, None);
        assert_eq!(
            mount_writable(disk).err().map(|e| e.kind()),
            Some(Ext4ErrorKind::ReadOnly)
        );
    }
}
