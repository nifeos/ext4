# ext4_server

[![check](https://github.com/nifeos/ext4/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/nifeos/ext4/actions/workflows/ci.yml?query=branch%3Amain)
[![proofs](https://github.com/nifeos/ext4/actions/workflows/proofs.yml/badge.svg?branch=main)](https://github.com/nifeos/ext4/actions/workflows/proofs.yml?query=branch%3Amain)
[![license](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue.svg)](https://github.com/nifeos/ext4#license)
[![minimum Rust version](https://img.shields.io/badge/rust-1.95%2B-blue.svg)](https://github.com/nifeos/ext4/blob/main/ext4/ext4_server/Cargo.toml)

The contract side of an ext4 file server: one confined server holding one block-device capability
and answering the file-service contract over an ext4 volume. The crate carries no ext4
implementation; `rsext4_volume` plugs one in through `Volume`.

The `SYNC` of a badge bound with `BIND_SYNC` leaves an empty journal on the device, so the next
mount has nothing to replay.

## EXAMPLES

```rust
use ext4_server::{BlockDevice, ErrorNumber, Sectors, Volume};

fn available_bytes<B: BlockDevice>(volume: &mut dyn Volume) -> Result<u64, ErrorNumber> {
    let statistics = volume.statistics();
    Ok(statistics.free_blocks * u64::from(statistics.block_size_bytes))
}
```

## Building and testing

```sh
cargo test
```

## BUGS

- The server lists symbolic links and special files but refuses to open them.
- A power cut loses up to the commit interval of acknowledged writes that no `SYNC` covered.
- On a volume without a journal, the `SYNC` of a sync-only badge (one bound with `BIND_SYNC`) does
  not mark the volume clean: only an unmount does, so the next `e2fsck` checks it in full.
- A file deleted while still open keeps its blocks past that `SYNC`; if it is not closed before the
  machine stops, the next writable mount finishes the deletion.
- `SETXATTR` of a kind other than `RAW` answers `EINVAL`, as an ext4 attribute keeps no kind.

## Minimum Rust version

Rust 1.95.

## License

Licensed under either of the MIT license (`LICENSE-MIT`) or the Apache License, Version 2.0
(`LICENSE-APACHE`), at your option.
