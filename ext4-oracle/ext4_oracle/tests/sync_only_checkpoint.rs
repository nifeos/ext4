//! A sync-only badge's `SYNC` leaves an empty journal on the device, and Linux's own tools judge it:
//! what a power cut keeps right after the reply is a sound volume that holds every synced byte even
//! when the journal is ignored, and a power cut after any later write loses nothing that a reply
//! acknowledged. The recovery flag stays set, as on any mounted volume, so the journal's own
//! superblock is what says the log is empty. The requests go through `Server::handle_and_commit`,
//! as the server program serves them, over an image `mkfs.ext4` makes. One test cuts the power during a mount's journal replay: the disk keeps the journal reset
//! and loses every write that no flush before the reset covered.
//!
//! Name: provisional, minted 2026-12-29 (UTC) by lane/sync-only-checkpoint.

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
    /// Whether the next journal reset ([`is_journal_reset`]) is refused.
    refuse_journal_reset: bool,
    /// Whether a journal reset was refused.
    journal_reset_refused: bool,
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
        if disk.refuse_journal_reset && is_journal_reset(data) {
            disk.refuse_journal_reset = false;
            disk.journal_reset_refused = true;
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
        let name = format!("sync-only-checkpoint-{test}-{}", std::process::id());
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
    /// A server over a writable mount of an 8 MiB ext4 image that `mkfs.ext4` makes with
    /// `features` (its `-O`) beside its defaults.
    fn new(scratch: &Scratch, features: &str) -> Self {
        let path = scratch.0.join("made.img");
        let path_text = path.to_str().unwrap();
        let made = Command::new("mkfs.ext4")
            .args(["-q", "-F", "-b", "4096", "-O", features, path_text, "8M"])
            .output()
            .expect("mkfs.ext4");
        assert!(made.status.success(), "mkfs.ext4: {made:?}");
        let disk = Rc::new(RefCell::new(Disk {
            image: std::fs::read(&path).unwrap(),
            log: Vec::new(),
            flushes: Vec::new(),
            refuse_journal_reset: false,
            journal_reset_refused: false,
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

    /// `s_start` of the journal's superblock on the disk ([`journal_start`]), or `None` when the
    /// disk holds no journal.
    fn journal_start(&self) -> Option<u32> {
        self.disk
            .borrow()
            .image
            .as_chunks::<{ block::BLOCK_BYTES }>()
            .0
            .iter()
            .find_map(|block| journal_start(block))
    }

    /// What a power cut now would certainly keep: every write that a flush followed, over
    /// `before`, the image when the log was last cleared.
    fn durable_image(&self, before: &[u8]) -> Vec<u8> {
        let disk = self.disk.borrow();
        let landed = disk.flushes.last().copied().unwrap_or(0);
        damaged_image(before, &disk.log, Damage::Cut { landed })
    }
}

/// `s_start` of `block` when it is the journal's superblock: the first block of the log to replay,
/// or 0 when there is nothing to replay. Such a block opens with the journal's magic number and
/// block type 4 (a version 2 superblock), and carries `s_start` in bytes 28..32, all big-endian.
fn journal_start(block: &[u8]) -> Option<u32> {
    let word = |at: usize| u32::from_be_bytes(block[at..at + 4].try_into().unwrap());
    (word(0) == 0xC03B_3998 && word(4) == 4).then(|| word(0x1C))
}

/// Whether the superblock at byte 1024 of `image` carries the journal's recovery flag: bit `0x4` of
/// the little-endian word of incompatible features at byte 0x60 of the superblock.
fn has_recovery_flag(image: &[u8]) -> bool {
    let word = image[1024 + 0x60..1024 + 0x64].try_into().unwrap();
    u32::from_le_bytes(word) & 0x4 != 0
}

/// Whether `block` is the journal's superblock with no log left to replay.
fn is_journal_reset(block: &[u8; block::BLOCK_BYTES]) -> bool {
    journal_start(block) == Some(0)
}

/// `length` bytes that differ along the file.
fn known_bytes(length: usize) -> Vec<u8> {
    (0..length).map(|i| (i % 251) as u8).collect()
}

/// A server with the sync-only badge bound and `/kept` written, its handle closed.
fn server_with_kept(scratch: &Scratch) -> Client {
    server_with_kept_over(scratch, "has_journal")
}

/// [`server_with_kept`], over an image made with `features`.
fn server_with_kept_over(scratch: &Scratch, features: &str) -> Client {
    let mut client = Client::new(scratch, features);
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
fn the_sync_only_sync_leaves_nothing_to_replay_on_the_device() {
    let scratch = Scratch::new("empty");
    let mut client = server_with_kept(&scratch);
    client.sync(UNBADGED);
    assert!(
        client.journal_start().is_some_and(|start| start != 0),
        "a SYNC on a handle only commits"
    );
    let before = client.disk.borrow().image.clone();
    client.disk.borrow_mut().log.clear();
    let earlier_flushes = client.disk.borrow().flushes.len();

    let count = client.sync(SYNC_ONLY);
    let flushes = client.disk.borrow().flushes.len();
    assert!(flushes > earlier_flushes);
    assert_eq!(count, flushes as u64);
    assert_eq!(client.journal_start(), Some(0));

    let durable = client.durable_image(&before);
    assert!(
        durable == client.disk.borrow().image,
        "the reply came before a flush covered every write"
    );
    let copy = scratch.copy(&durable);
    // Neither `e2fsck -fn` nor `debugfs` replays the journal, so these judge what is in place.
    let checked = run("e2fsck", &["-fn"], &copy);
    assert!(checked.status.success(), "e2fsck -fn: {checked:?}");
    assert_eq!(read_back(&copy, "kept"), known_bytes(10_000));
    // A boot-time check exits 0 only when it did not check the whole volume.
    let booted = run("e2fsck", &["-p"], &copy);
    assert!(booted.status.success(), "e2fsck -p: {booted:?}");
    recover(&copy, "a cut right after the reply");
    assert_eq!(read_back(&copy, "kept"), known_bytes(10_000));
}

#[test]
#[cfg_attr(miri, ignore = "starts mkfs.ext4, which Miri cannot")]
fn a_write_after_the_checkpoint_survives_a_power_cut() {
    let scratch = Scratch::new("cut");
    let mut client = server_with_kept(&scratch);
    client.sync(SYNC_ONLY);
    let pristine = client.disk.borrow().image.clone();
    assert!(
        has_recovery_flag(&pristine),
        "without the flag no reader would replay the next commit"
    );
    client.disk.borrow_mut().log.clear();
    client.disk.borrow_mut().flushes.clear();

    let handle = client.named(file_system::Operation::CREATE, b"later");
    let created = client.disk.borrow().log.len();
    let later = known_bytes(5_000);
    client.write(handle, &later);
    let written = client.disk.borrow().log.len();

    let disk = client.disk.borrow();
    assert!(has_recovery_flag(&disk.image));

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
fn an_open_deleted_file_leaves_the_journal_empty_and_goes_at_recovery() {
    let scratch = Scratch::new("open");
    let mut client = server_with_kept(&scratch);
    let handle = client.named(file_system::Operation::CREATE, b"gone");
    client.write(handle, &known_bytes(5_000));
    client.named(file_system::Operation::UNLINK, b"gone");

    client.sync(SYNC_ONLY);
    assert_eq!(client.journal_start(), Some(0));
    let copy = scratch.copy(&client.disk.borrow().image);
    recover(&copy, "with the deleted file open");
    assert_eq!(read_back(&copy, "kept"), known_bytes(10_000));
    assert!(!exists(&copy, "gone"));

    let read = file_system::Operation::READ;
    assert_eq!(client.call(UNBADGED, read, handle, 5_000, 0), 5_000);
    assert_eq!(client.window[..5_000], known_bytes(5_000));
    let close = file_system::Operation::CLOSE;
    assert_eq!(client.call(UNBADGED, close, handle, 0, 0), 0);
    client.sync(SYNC_ONLY);
    assert_eq!(client.journal_start(), Some(0));
}

#[test]
#[cfg_attr(miri, ignore = "starts mkfs.ext4, which Miri cannot")]
fn a_volume_without_a_journal_is_synced_in_place() {
    let scratch = Scratch::new("no-journal");
    let mut client = server_with_kept_over(&scratch, "^has_journal");
    assert_eq!(client.journal_start(), None);

    let count = client.sync(SYNC_ONLY);
    let disk = client.disk.borrow();
    assert_eq!(count, disk.flushes.len() as u64);
    assert_eq!(disk.flushes.last(), Some(&disk.log.len()));
    let copy = scratch.copy(&disk.image);
    recover(&copy, "a volume without a journal");
    assert_eq!(read_back(&copy, "kept"), known_bytes(10_000));
}

#[test]
#[cfg_attr(miri, ignore = "starts mkfs.ext4, which Miri cannot")]
fn a_refused_journal_reset_fails_the_sync_and_loses_nothing() {
    let scratch = Scratch::new("refused");
    let mut client = server_with_kept(&scratch);
    client.sync(UNBADGED);
    client.disk.borrow_mut().refuse_journal_reset = true;

    let sync = file_system::Operation::SYNC;
    let refused = client.call(SYNC_ONLY, sync, file_system::ROOT, 0, 0);
    assert_eq!(refused, ext4_server::INPUT_OUTPUT_ERROR.word());
    assert!(
        client.disk.borrow().journal_reset_refused,
        "the journal reset was not attempted"
    );
    assert!(client.journal_start().is_some_and(|start| start != 0));

    // `rsext4` aborts its journal on the failure, as Linux does, so only a new mount recovers.
    let retried = client.call(SYNC_ONLY, sync, file_system::ROOT, 0, 0);
    assert_eq!(retried, ext4_server::INPUT_OUTPUT_ERROR.word());

    let copy = scratch.copy(&client.disk.borrow().image);
    recover(&copy, "after the refused journal reset");
    assert_eq!(read_back(&copy, "kept"), known_bytes(10_000));
}

#[test]
#[cfg_attr(miri, ignore = "starts mkfs.ext4, which Miri cannot")]
fn a_cut_that_keeps_the_journal_reset_keeps_the_synced_file() {
    let scratch = Scratch::new("replay");
    let mut client = server_with_kept(&scratch);
    client.sync(UNBADGED);
    assert!(
        client.journal_start().is_some_and(|start| start != 0),
        "the journal is not empty"
    );
    let journaled = client.disk.borrow().image.clone();
    drop(client);

    let disk = Rc::new(RefCell::new(Disk {
        image: journaled.clone(),
        log: Vec::new(),
        flushes: Vec::new(),
        refuse_journal_reset: false,
        journal_reset_refused: false,
    }));
    let mounted =
        volume::mount_writable_with_clock(Device(Rc::clone(&disk)), Unset).expect("mount");
    drop(mounted);

    let disk = disk.borrow();
    let reset = disk
        .log
        .iter()
        .position(|write| is_journal_reset(&write.data))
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
