# ext4_oracle

[![check](https://github.com/nifeos/ext4/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/nifeos/ext4/actions/workflows/ci.yml?query=branch%3Amain)
[![proofs](https://github.com/nifeos/ext4/actions/workflows/proofs.yml/badge.svg?branch=main)](https://github.com/nifeos/ext4/actions/workflows/proofs.yml?query=branch%3Amain)
[![license](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue.svg)](https://github.com/nifeos/ext4#license)
[![minimum Rust version](https://img.shields.io/badge/rust-1.88%2B-blue.svg)](https://github.com/nifeos/ext4/blob/main/ext4-oracle/ext4_oracle/Cargo.toml)

The ext4 read-and-write test harness: it compares `ext4_server` and `rsext4` against `debugfs` and
`e2fsck` over generated images, and records the crash and maturity sweeps as expected tables. The
crate builds the test binaries and the small shared library they link.

## EXAMPLES

```sh
cargo test
cargo build --bin ext4_oracle_crash
```

## Building and testing

The integration tests build images with `mkfs.ext4` and check results with `debugfs` and `e2fsck`,
so those tools must be installed.

## BUGS

- The crash judge is `e2fsprogs`, not a Linux kernel mount.
- The reordering sweep samples a few orders per flush interval rather than checking every order.
- The Linux guest sweeps need QEMU, Kernel Virtual Machine (KVM) and the external corpus tools, so the host test run does
  not execute them.

## Minimum Rust version

Rust 1.88.

## License

Licensed under either of the MIT license (`LICENSE-MIT`) or the Apache License, Version 2.0
(`LICENSE-APACHE`), at your option.
