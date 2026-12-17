# rsext4_volume

[![check](https://github.com/nifeos/ext4/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/nifeos/ext4/actions/workflows/ci.yml?query=branch%3Amain)
[![proofs](https://github.com/nifeos/ext4/actions/workflows/proofs.yml/badge.svg?branch=main)](https://github.com/nifeos/ext4/actions/workflows/proofs.yml?query=branch%3Amain)
[![license](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue.svg)](https://github.com/nifeos/ext4#license)
[![minimum Rust version](https://img.shields.io/badge/rust-1.88%2B-blue.svg)](https://github.com/nifeos/ext4/blob/main/ext4/rsext4_volume/Cargo.toml)

An `rsext4` mount as `ext4_server`'s `Volume`, over any block device the server can read. The
adapter mounts images read-only or read-write, formats new volumes and carries the wall clock into
the filesystem's timestamps.

## EXAMPLES

```rust
use ext4_server::{BlockDevice, ErrorNumber};
use rsext4_volume::{FORMAT_RANDOM_BYTES, format, mount_writable};

fn make_volume<B: BlockDevice>(blocks: B) -> Result<(), ErrorNumber> {
    format(blocks, [0x5a; FORMAT_RANDOM_BYTES]).map_err(|_| ErrorNumber::default())
}
```

## Building and testing

```sh
cargo test
```

## BUGS

- Every formatted volume uses the given random bytes, and the caller must draw fresh bytes for a
  new volume.
- A device whose logical block size cannot be read is mounted without write support.

## Minimum Rust version

Rust 1.88.

## License

Licensed under either of the MIT license (`LICENSE-MIT`) or the Apache License, Version 2.0
(`LICENSE-APACHE`), at your option.
