//! The identity `ext4_from_tree` gives an image: its universally unique identifier (UUID) and its
//! directory hash seed, drawn for each image or taken from the seed argument.
//!
//! Name: provisional, minted 2026-12-25 (UTC) by lane/37-image-identity, after the tool it runs.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

/// Where the superblock holds the UUID.
const UUID_AT: usize = 1024 + 0x68;
/// Where the superblock holds the directory hash seed.
const HASH_SEED_AT: usize = 1024 + 0xec;

/// A seed whose halves both change under [`version_4`], with letters in it to write in either case.
const SEED: &str = "f0f1f2f3f4f5f6f7f8f9fafbfcfdfeffe0e1e2e3e4e5e6e7e8e9eaebecedeeef";

/// A test's own directory, holding the tree an image is made from; removed when the test ends.
struct Work(PathBuf);

impl Work {
    fn new(test: &str) -> Self {
        let at = std::env::temp_dir().join(format!("ext4_from_tree-{}-{test}", std::process::id()));
        let tree = at.join("tree");
        std::fs::create_dir_all(tree.join("directory")).expect("make the tree");
        std::fs::write(tree.join("directory/file"), [0x5a; 10_000]).expect("write the file");
        std::os::unix::fs::symlink("directory/file", tree.join("link")).expect("make the link");
        Self(at)
    }

    fn path(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }

    /// Run the tool on a 32 MiB image at `image`, with `seed` as its fourth argument if given.
    fn run(&self, image: &Path, seed: Option<&str>) -> Output {
        Command::new(env!("CARGO_BIN_EXE_ext4_from_tree"))
            .arg(image)
            .arg("32")
            .arg(self.path("tree"))
            .args(seed)
            .env("SOURCE_DATE_EPOCH", "1600000000")
            .output()
            .expect("run ext4_from_tree")
    }

    /// The bytes of a new image called `name`.
    fn image(&self, name: &str, seed: Option<&str>) -> Vec<u8> {
        let image = self.path(name);
        let done = self.run(&image, seed);
        assert!(done.status.success(), "{done:?}");
        std::fs::read(image).expect("read the image")
    }
}

impl Drop for Work {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn field(image: &[u8], at: usize) -> [u8; 16] {
    image[at..at + 16].try_into().expect("16 bytes")
}

/// `bytes` with the version and variant bits of a version 4 UUID, as RFC (Request for Comments)
/// 9562 says.
fn version_4(mut bytes: [u8; 16]) -> [u8; 16] {
    bytes[6] = 0x40 | (bytes[6] & 0x0f);
    bytes[8] = 0x80 | (bytes[8] & 0x3f);
    bytes
}

/// The bytes 32 hexadecimal digits spell.
fn half(digits: &str) -> [u8; 16] {
    u128::from_str_radix(digits, 16)
        .expect("hexadecimal digits")
        .to_be_bytes()
}

#[test]
#[cfg_attr(miri, ignore = "starts a program, which Miri cannot")]
fn two_images_without_a_seed_have_identities_of_their_own() {
    let work = Work::new("drawn");
    let one = work.image("one.img", None);
    let other = work.image("other.img", None);
    for at in [UUID_AT, HASH_SEED_AT] {
        let (a, b) = (field(&one, at), field(&other, at));
        assert_ne!(a, b, "field at {at:#x}");
        assert_eq!(a, version_4(a), "field at {at:#x}");
        assert_eq!(b, version_4(b), "field at {at:#x}");
    }
}

#[test]
#[cfg_attr(miri, ignore = "starts a program, which Miri cannot")]
fn one_seed_makes_one_image() {
    let work = Work::new("seeded");
    let one = work.image("one.img", Some(SEED));
    assert!(
        one == work.image("again.img", Some(SEED)),
        "one seed, other bytes"
    );
    assert_eq!(field(&one, UUID_AT), version_4(half(&SEED[..32])));
    assert_eq!(field(&one, HASH_SEED_AT), version_4(half(&SEED[32..])));
    assert!(
        one == work.image("upper.img", Some(&SEED.to_ascii_uppercase())),
        "upper-case digits, other bytes"
    );

    let last_digit_changed = format!("{}0", &SEED[..63]);
    let near = work.image("near.img", Some(&last_digit_changed));
    assert_eq!(field(&near, UUID_AT), field(&one, UUID_AT));
    assert_ne!(field(&near, HASH_SEED_AT), field(&one, HASH_SEED_AT));
}

#[test]
#[cfg_attr(miri, ignore = "starts a program, which Miri cannot")]
fn a_seed_that_is_not_64_hexadecimal_digits_is_refused() {
    let work = Work::new("refused");
    let image = work.path("kept.img");
    std::fs::write(&image, b"an earlier image").expect("write the earlier image");
    for seed in [
        SEED[..63].to_string(),
        format!("{SEED}0"),
        format!("{}g", &SEED[..63]),
        format!("+{}", &SEED[..63]),
        String::new(),
    ] {
        let done = work.run(&image, Some(&seed));
        assert_eq!(done.status.code(), Some(64), "seed {seed:?}: {done:?}");
        assert_eq!(
            std::fs::read(&image).expect("read the earlier image"),
            b"an earlier image",
            "seed {seed:?}"
        );
    }
}
