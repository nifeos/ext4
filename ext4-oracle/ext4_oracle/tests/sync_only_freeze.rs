//! A sync-only badge's `SYNC` leaves the volume clean on the device, and Linux's own tools judge
//! it: `e2fsck` finds nothing to replay after the freeze, and a power cut after any later write
//! loses nothing that a reply acknowledged. The requests go through
//! `Server::handle_and_commit`, as the server program serves them, over an image `mkfs.ext4`
//! makes. One test cuts the power during a mount's journal replay: the disk keeps the journal reset
//! and loses every write that no flush before the reset covered.
//!
//! Name: provisional, minted 2026-12-25 (UTC) by lane/37-sync-only-freeze.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::rc::Rc;

use ext4_oracle_manifest::volume::{self, Ext4Volume, WallClock};
use ext4_server::{BlockDevice, ErrorNumber, Server};
use moho_abi::{block, file_system};
use write_log_damage::{Damage, Write, damaged_image};

/// The badge the unbadged caller sends under.
const UNBADGED: u64 = 0;

/// The badge bound to `SYNC` and nothing else.
const SYNC_ONLY: u64 = 4;

/// What the disk holds and what it was asked to do.
struct Disk {
    image: Vec<u8>,
    /// Every block write, in the order the disk saw them.
    log: Vec<Write>,
    /// For each flush, how many writes the disk had seen before it.
    flushes: Vec<usize>,
    /// Whether the next write of a clean superblock is refused.
    refuse_clean_superblock: bool,
    /// Whether a clean superblock write was refused.
    clean_superblock_write_refused: bool,
}

/// A device over a [`Disk`] the test also holds.
#[derive(Clone)]
struct Device(Rc<RefCell<Disk>>);

impl BlockDevice for Device {
    fn read_block(
        &mut self,
        index: u64,
        out: &mut [u8; block::BLOCK_BYTES],
    ) -> Result<(), ErrorNumber> {
        let at = index as usize * block::BLOCK_BYTES;
        let disk = self.0.borrow();
        let bytes = disk
            .image
            .get(at..at + block::BLOCK_BYTES)
            .ok_or(ext4_server::INPUT_OUTPUT_ERROR)?;
        out.copy_from_slice(bytes);
        Ok(())
    }

    fn size_bytes(&self) -> u64 {
        self.0.borrow().image.len() as u64
    }

    fn write_block(
        &mut self,
        index: u64,
        data: &[u8; block::BLOCK_BYTES],
    ) -> Result<(), ErrorNumber> {
        let at = index as usize * block::BLOCK_BYTES;
        let mut disk = self.0.borrow_mut();
        if disk.refuse_clean_superblock && index == 0 && !has_recovery_flag(&data[1024..]) {
            disk.refuse_clean_superblock = false;
            disk.clean_superblock_write_refused = true;
            return Err(ext4_server::INPUT_OUTPUT_ERROR);
        }
        disk.image
            .get_mut(at..at + block::BLOCK_BYTES)
            .ok_or(ext4_server::INPUT_OUTPUT_ERROR)?
            .copy_from_slice(data);
        disk.log.push(Write {
            block: index,
            data: *data,
        });
        Ok(())
    }

    fn flush(&mut self) -> Result<u64, ErrorNumber> {
        let mut disk = self.0.borrow_mut();
        let writes = disk.log.len();
        disk.flushes.push(writes);
        Ok(disk.flushes.len() as u64)
    }

    fn logical_block_size_bytes(&mut self) -> Result<u32, ErrorNumber> {
        Ok(512)
    }
}

/// A clock that cannot say, so that each change carries the fixed time.
#[derive(Clone)]
struct Unset;

impl WallClock for Unset {
    fn wall_nanoseconds(&self) -> Option<u64> {
        None
    }
}

/// A directory of one test's own, removed when the test ends.
struct Scratch(PathBuf);

impl Scratch {
    fn new(test: &str) -> Self {
        let name = format!("sync-only-freeze-{test}-{}", std::process::id());
        let path = std::env::temp_dir().join(name);
        std::fs::create_dir_all(&path).unwrap();
        Scratch(path)
    }

    /// `image` as a file in the directory, replacing the last one.
    fn copy(&self, image: &[u8]) -> PathBuf {
        let path = self.0.join("copy.img");
        std::fs::write(&path, image).unwrap();
        path
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn run(program: &str, arguments: &[&str], image: &Path) -> Output {
    Command::new(program)
        .args(arguments)
        .arg(image)
        .output()
        .unwrap_or_else(|e| panic!("{program}: {e}"))
}

/// The server over a disk, and the client's window onto it.
struct Client {
    server: Server<Ext4Volume<Device>>,
    disk: Rc<RefCell<Disk>>,
    window: Vec<u8>,
}

impl Client {
    /// A server over a writable mount of an 8 MiB ext4 image that `mkfs.ext4` makes.
    fn new(scratch: &Scratch) -> Self {
        let path = scratch.0.join("made.img");
        let path_text = path.to_str().unwrap();
        let made = Command::new("mkfs.ext4")
            .args(["-q", "-F", "-b", "4096", path_text, "8M"])
            .output()
            .expect("mkfs.ext4");
        assert!(made.status.success(), "mkfs.ext4: {made:?}");
        let disk = Rc::new(RefCell::new(Disk {
            image: std::fs::read(&path).unwrap(),
            log: Vec::new(),
            flushes: Vec::new(),
            refuse_clean_superblock: false,
            clean_superblock_write_refused: false,
        }));
        let device = Device(Rc::clone(&disk));
        let mounted = volume::mount_writable_with_clock(device, Unset).expect("mount");
        Client {
            server: Server::new(mounted),
            disk,
            window: vec![0; 16_384],
        }
    }

    /// One request and its commit, with the reply word.
    fn call(
        &mut self,
        badge: u64,
        operation: file_system::Operation,
        handle: u64,
        length: u64,
        argument: u64,
    ) -> i64 {
        let word = file_system::request(operation, handle, length).expect("a request");
        self.server
            .handle_and_commit(0, badge, word, argument, &mut self.window)
            .0
    }

    /// A request on the root that carries `name`, with a reply that is not an error.
    fn named(&mut self, operation: file_system::Operation, name: &[u8]) -> u64 {
        self.window[..name.len()].copy_from_slice(name);
        let length = name.len() as u64;
        let reply = self.call(UNBADGED, operation, file_system::ROOT, length, 0);
        u64::try_from(reply).unwrap_or_else(|_| panic!("{operation:?} answered {reply}"))
    }

    /// Write `data` at the start of the file behind `handle`.
    fn write(&mut self, handle: u64, data: &[u8]) {
        self.window[..data.len()].copy_from_slice(data);
        let length = data.len() as u64;
        let reply = self.call(UNBADGED, file_system::Operation::WRITE, handle, length, 0);
        assert_eq!(reply, data.len() as i64);
    }

    /// `SYNC` on the root under `badge`: the flush count.
    fn sync(&mut self, badge: u64) -> u64 {
        let operation = file_system::Operation::SYNC;
        let reply = self.call(badge, operation, file_system::ROOT, 0, 0);
        u64::try_from(reply).unwrap_or_else(|_| panic!("SYNC answered {reply}"))
    }

    /// Whether the superblock carries the journal's recovery flag.
    fn has_recovery_flag(&self) -> bool {
        has_recovery_flag(&self.disk.borrow().image[1024..])
    }
}

/// Bit `0x4` of the little-endian word of incompatible features at byte 0x60 of `superblock`.
fn has_recovery_flag(superblock: &[u8]) -> bool {
    let mut word = [0u8; 4];
    word.copy_from_slice(&superblock[0x60..0x64]);
    u32::from_le_bytes(word) & 0x4 != 0
}

/// Whether `write` writes the journal's superblock with no log left to replay: the journal's magic
/// number and block type 4 (a version 2 superblock) in the first eight bytes, and `s_start` zero in
/// bytes 28..32, all big-endian.
fn is_journal_reset(write: &Write) -> bool {
    let word = |at: usize| u32::from_be_bytes(write.data[at..at + 4].try_into().unwrap());
    word(0) == 0xC03B_3998 && word(4) == 4 && word(0x1C) == 0
}

/// `length` bytes that differ along the file.
fn known_bytes(length: usize) -> Vec<u8> {
    (0..length).map(|i| (i % 251) as u8).collect()
}

/// A server with the sync-only badge bound and `/kept` written, its handle closed.
fn server_with_kept(scratch: &Scratch) -> Client {
    let mut client = Client::new(scratch);
    let operation = file_system::Operation::BIND_SYNC;
    assert_eq!(client.call(UNBADGED, operation, 0, 0, SYNC_ONLY), 0);
    let handle = client.named(file_system::Operation::CREATE, b"kept");
    client.write(handle, &known_bytes(10_000));
    let close = file_system::Operation::CLOSE;
    assert_eq!(client.call(UNBADGED, close, handle, 0, 0), 0);
    client
}

/// The bytes of `/name` as `debugfs` reads them.
fn read_back(image: &Path, name: &str) -> Vec<u8> {
    let request = format!("cat /{name}");
    let read = run("debugfs", &["-R", &request], image);
    assert!(read.status.success(), "debugfs: {read:?}");
    read.stdout
}

/// Whether `/name` is in the root directory, as `debugfs` lists it.
fn exists(image: &Path, name: &str) -> bool {
    let listed = run("debugfs", &["-R", "ls -p /"], image);
    assert!(listed.status.success(), "debugfs: {listed:?}");
    String::from_utf8_lossy(&listed.stdout)
        .lines()
        .any(|line| line.split('/').nth(5) == Some(name))
}

/// The problems an `e2fsck -fy` run reported: the line filter of `repairs` in
/// `src/bin/ext4_oracle_crash.rs`, which a binary does not export. The version, the pass headings,
/// the journal recovery, the orphan cleanup, the modified banner and the summary are not problems.
fn repairs(stdout: &[u8]) -> String {
    String::from_utf8_lossy(stdout)
        .lines()
        .filter(|l| {
            !l.starts_with("e2fsck ")
                && !l.starts_with("Pass ")
                && !(l.contains(" files (") && l.ends_with(" blocks"))
                && !l.contains("recovering journal")
                && !l.starts_with("Truncating orphaned inode ")
                && !l.starts_with("Clearing orphaned inode ")
                && !l.contains("FILE SYSTEM WAS MODIFIED")
                && !l.trim().is_empty()
        })
        .collect::<Vec<_>>()
        .join(" | ")
}

/// Recover `image` as a mount after a power cut would, and require a clean volume after.
fn recover(image: &Path, context: &str) {
    let repaired = run("e2fsck", &["-fy"], image);
    let problems = repairs(&repaired.stdout);
    let code = repaired.status.code();
    assert!(
        matches!(code, Some(0 | 1)) && problems.is_empty(),
        "{context}: e2fsck -fy exit {code:?}: {problems}"
    );
    let checked = run("e2fsck", &["-fn"], image);
    assert!(
        checked.status.success(),
        "{context}: e2fsck -fn: {checked:?}"
    );
}

#[test]
#[cfg_attr(miri, ignore = "starts mkfs.ext4, which Miri cannot")]
fn the_sync_only_sync_leaves_the_volume_clean_on_the_device() {
    let scratch = Scratch::new("clean");
    let mut client = server_with_kept(&scratch);
    client.sync(UNBADGED);
    assert!(
        client.has_recovery_flag(),
        "a SYNC on a handle only commits"
    );

    let count = client.sync(SYNC_ONLY);
    assert_eq!(count, client.disk.borrow().flushes.len() as u64);
    assert!(!client.has_recovery_flag());
    let copy = scratch.copy(&client.disk.borrow().image);
    let checked = run("e2fsck", &["-fn"], &copy);
    assert!(checked.status.success(), "e2fsck -fn: {checked:?}");
    let report = String::from_utf8_lossy(&checked.stdout);
    assert!(!report.lines().any(|l| l.contains("journal")), "{report}");
    assert_eq!(read_back(&copy, "kept"), known_bytes(10_000));
}

#[test]
#[cfg_attr(miri, ignore = "starts mkfs.ext4, which Miri cannot")]
fn a_write_after_the_freeze_survives_a_power_cut() {
    let scratch = Scratch::new("cut");
    let mut client = server_with_kept(&scratch);
    client.sync(SYNC_ONLY);
    let pristine = client.disk.borrow().image.clone();
    client.disk.borrow_mut().log.clear();
    client.disk.borrow_mut().flushes.clear();

    let handle = client.named(file_system::Operation::CREATE, b"later");
    let created = client.disk.borrow().log.len();
    let later = known_bytes(5_000);
    client.write(handle, &later);
    let written = client.disk.borrow().log.len();

    let disk = client.disk.borrow();
    assert_eq!(disk.log[0].block, 0);
    assert!(has_recovery_flag(&disk.log[0].data[1024..]));
    assert_eq!(disk.flushes[0], 1);

    for landed in 0..=disk.log.len() {
        let context = format!("cut after {landed} of {} writes", disk.log.len());
        let image = damaged_image(&pristine, &disk.log, Damage::Cut { landed });
        let copy = scratch.copy(&image);
        recover(&copy, &context);
        assert_eq!(read_back(&copy, "kept"), known_bytes(10_000), "{context}");
        let present = exists(&copy, "later");
        assert!(present || landed < created, "{context}: later is absent");
        if present {
            let bytes = read_back(&copy, "later");
            let whole = bytes == later;
            assert!(
                whole || (landed < written && bytes.is_empty()),
                "{context}: later holds {} bytes",
                bytes.len()
            );
        }
    }
}

#[test]
#[cfg_attr(miri, ignore = "starts mkfs.ext4, which Miri cannot")]
fn an_open_deleted_file_is_committed_alone() {
    let scratch = Scratch::new("open");
    let mut client = server_with_kept(&scratch);
    let handle = client.named(file_system::Operation::CREATE, b"gone");
    client.write(handle, &known_bytes(5_000));
    client.named(file_system::Operation::UNLINK, b"gone");

    client.sync(SYNC_ONLY);
    assert!(client.has_recovery_flag());
    let copy = scratch.copy(&client.disk.borrow().image);
    recover(&copy, "with the deleted file open");
    assert_eq!(read_back(&copy, "kept"), known_bytes(10_000));
    assert!(!exists(&copy, "gone"));

    let close = file_system::Operation::CLOSE;
    assert_eq!(client.call(UNBADGED, close, handle, 0, 0), 0);
    client.sync(SYNC_ONLY);
    assert!(!client.has_recovery_flag());
}

#[test]
#[cfg_attr(miri, ignore = "starts mkfs.ext4, which Miri cannot")]
fn a_sync_after_a_refused_clean_superblock_write_writes_it_again() {
    let scratch = Scratch::new("retry");
    let mut client = server_with_kept(&scratch);
    client.sync(UNBADGED);
    assert!(
        client.has_recovery_flag(),
        "a SYNC on a handle only commits"
    );
    client.disk.borrow_mut().refuse_clean_superblock = true;

    let refused = client.call(
        SYNC_ONLY,
        file_system::Operation::SYNC,
        file_system::ROOT,
        0,
        0,
    );
    assert_eq!(refused, ext4_server::INPUT_OUTPUT_ERROR.word());
    assert!(
        client.disk.borrow().clean_superblock_write_refused,
        "the clean superblock write was not attempted"
    );
    assert!(
        client.has_recovery_flag(),
        "the refused write left the flag set"
    );

    let retried = client.call(
        SYNC_ONLY,
        file_system::Operation::SYNC,
        file_system::ROOT,
        0,
        0,
    );
    assert!(retried >= 0, "the retried SYNC answered {retried}");
    assert!(
        !client.has_recovery_flag(),
        "the retried SYNC answered {retried} and left the recovery flag set"
    );
}

#[test]
#[cfg_attr(miri, ignore = "starts mkfs.ext4, which Miri cannot")]
fn a_cut_that_keeps_the_journal_reset_keeps_the_synced_file() {
    let scratch = Scratch::new("replay");
    let mut client = server_with_kept(&scratch);
    client.sync(UNBADGED);
    assert!(client.has_recovery_flag(), "the journal is not empty");
    let journaled = client.disk.borrow().image.clone();
    drop(client);

    let disk = Rc::new(RefCell::new(Disk {
        image: journaled.clone(),
        log: Vec::new(),
        flushes: Vec::new(),
        refuse_clean_superblock: false,
        clean_superblock_write_refused: false,
    }));
    let mounted =
        volume::mount_writable_with_clock(Device(Rc::clone(&disk)), Unset).expect("mount");
    drop(mounted);

    let disk = disk.borrow();
    let reset = disk
        .log
        .iter()
        .position(is_journal_reset)
        .expect("the replay resets the journal superblock");
    let flush = disk
        .flushes
        .iter()
        .copied()
        .filter(|&count| count <= reset)
        .max()
        .expect("a flush precedes the journal reset");
    let mut image = journaled.clone();
    for (index, write) in disk.log.iter().enumerate() {
        if index < flush || index == reset {
            let at = write.block as usize * block::BLOCK_BYTES;
            image[at..at + block::BLOCK_BYTES].copy_from_slice(&write.data);
        }
    }
    drop(disk);

    let copy = scratch.copy(&image);
    recover(&copy, "a cut that keeps the journal reset");
    assert_eq!(read_back(&copy, "kept"), known_bytes(10_000));
}
