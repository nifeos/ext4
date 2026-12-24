# ext4_server_program

[![check](https://github.com/nifeos/ext4/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/nifeos/ext4/actions/workflows/ci.yml?query=branch%3Amain)
[![proofs](https://github.com/nifeos/ext4/actions/workflows/proofs.yml/badge.svg?branch=main)](https://github.com/nifeos/ext4/actions/workflows/proofs.yml?query=branch%3Amain)
[![license](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue.svg)](https://github.com/nifeos/ext4#license)
[![minimum Rust version](https://img.shields.io/badge/rust-1.95%2B-blue.svg)](https://github.com/nifeos/ext4/blob/main/ext4/ext4_server_program/Cargo.toml)

The ext4 server program and its formatter: `ext4_server` serves an `rsext4` mount of a block device
to every client window the kernel maps, and `ext4_formatter` writes an empty ext4 filesystem into
the data partition.

## EXAMPLES

```sh
cargo build --bin ext4_server_program
cargo build --bin ext4_formatter
```

## Building and testing

The binaries run on the bare-metal targets only. A Linux host also links them, to check that the
package compiles and links. The host tests cover the crash injector and the shared pure helpers.

```sh
cargo test
```

## BUGS

- A commit and its flushes for every mutating request cost write speed.
- `rsext4` writes its journal a block at a time, so a create issues several block calls.
- Every build carries the crash injector, which only the starter can arm.
- A binary built for a Linux host links but does not run. It links only in the dev profile, for a
  `-linux-gnu` target. Pass `--target` with a bare-metal target for one that runs.
- Nothing relocates a position-independent program, so an `x86_64-unknown-none` build needs
  `-C relocation-model=static`. The repository's `.cargo/config.toml` sets it. Cargo reads that file
  only when it runs inside the repository, and a `RUSTFLAGS` environment variable replaces the
  setting, so add the option there too.

## Minimum Rust version

Rust 1.95.

## License

Licensed under either of the MIT license (`LICENSE-MIT`) or the Apache License, Version 2.0
(`LICENSE-APACHE`), at your option.
