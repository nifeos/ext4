//! What the test binaries share: the manifest fields the two readers print ([`manifest`]), the
//! Cyclic Redundancy Check (CRC32C) path every binary takes before it mounts ([`crc32c_path`]), and the server path's
//! `rsext4` adapter ([`volume`], the `rsext4_volume` crate, which the ext4 fuzz targets
//! (`ext4-oracle/ext4_oracle_fuzz`) and the on-target server program link too).
//!
//! Name: provisional, minted 2026-11-26 (UTC) by milestone/190-ext4-test-three-architectures,
//! for the index the library's root became; the library keeps the name `ext4_oracle_manifest`.
//! calef names files.

pub mod crc32c_path;
pub mod manifest;
pub use manifest::{fnv, hex, hex_or_text, namespace};
pub use rsext4_volume as volume;
