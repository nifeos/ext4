//! Pure helpers shared by the `ext4_server_program` binaries: the crash injector that arms one
//! request and tears one block write when a test starter asks for it.
//!
//! Name: provisional, minted 2026-12-08 (UTC) by lane/1131-ext4-cut-over.

#![no_std]

/// The crash injector, armed by a non-zero first `START` argument other than the stop order and
/// inert otherwise, under the rules the `RedoxFS` server's crash test follows. The program dies
/// inside the `WRITE` request the first argument counts, from
/// 1, after letting through as many block writes in it as the second argument says, laying the
/// first bytes of the last one, as many as the third argument says, over the old block. It sends
/// the readiness word on the readiness endpoint and traps. Zero, on every boot but a test's, leaves
/// it inert.
/// `system_initializer`'s restart probe passes `[2, 1, 2048]`.
pub mod inject {
    use core::sync::atomic::{AtomicU64, Ordering};

    /// Which `WRITE` request to die in, from 1. Zero means never.
    ///
    /// Name: provisional, minted 2026-12-08 (UTC) by lane/1131-ext4-cut-over.
    pub static AT_WRITE: AtomicU64 = AtomicU64::new(0);
    /// Block writes to allow inside that request before dying.
    ///
    /// Name: provisional, minted 2026-12-08 (UTC) by lane/1131-ext4-cut-over.
    pub static AFTER_BLOCKS: AtomicU64 = AtomicU64::new(0);
    /// Bytes of the final block that reach the disk (0 means the write never happens).
    ///
    /// Name: provisional, minted 2026-12-08 (UTC) by lane/1131-ext4-cut-over.
    pub static TEAR_BYTES: AtomicU64 = AtomicU64::new(0);
    static WRITES_SEEN: AtomicU64 = AtomicU64::new(0);
    static BLOCKS: AtomicU64 = AtomicU64::new(0);
    static ARMED: AtomicU64 = AtomicU64::new(0);

    /// The serve loop begins a `WRITE`: arm the injector if this is the one.
    ///
    /// Name: provisional, minted 2026-12-08 (UTC) by lane/1131-ext4-cut-over.
    pub fn note_write() {
        let at = AT_WRITE.load(Ordering::Relaxed);
        if at != 0 && WRITES_SEEN.fetch_add(1, Ordering::Relaxed) + 1 == at {
            ARMED.store(1, Ordering::Relaxed);
        }
    }

    /// Whether this `WRITE` is the one to die in, so its block writes go one at a time and each
    /// passes [`tear_now`].
    ///
    /// Name: provisional, minted 2026-12-09 (UTC) by lane/ext4-server-operation-cost.
    pub fn is_armed() -> bool {
        ARMED.load(Ordering::Relaxed) != 0
    }

    /// Before each block write: `Some(n)` when this is the one to tear at `n` bytes and die on.
    ///
    /// Name: provisional, minted 2026-12-08 (UTC) by lane/1131-ext4-cut-over.
    pub fn tear_now() -> Option<usize> {
        if ARMED.load(Ordering::Relaxed) == 0 {
            return None;
        }
        let n = BLOCKS.fetch_add(1, Ordering::Relaxed) + 1;
        (n == AFTER_BLOCKS.load(Ordering::Relaxed))
            .then(|| TEAR_BYTES.load(Ordering::Relaxed) as usize)
    }
}

#[cfg(test)]
mod tests {
    use super::inject;
    use core::sync::atomic::Ordering;

    #[test]
    fn the_injector_arms_on_the_chosen_write_and_tears_the_chosen_block() {
        inject::AT_WRITE.store(0, Ordering::Relaxed);
        assert!(!inject::is_armed());
        assert_eq!(inject::tear_now(), None);
        inject::note_write();
        assert!(!inject::is_armed());

        inject::AT_WRITE.store(2, Ordering::Relaxed);
        inject::AFTER_BLOCKS.store(2, Ordering::Relaxed);
        inject::TEAR_BYTES.store(512, Ordering::Relaxed);
        inject::note_write();
        assert!(!inject::is_armed());
        inject::note_write();
        assert!(inject::is_armed());
        assert_eq!(inject::tear_now(), None);
        assert_eq!(inject::tear_now(), Some(512));
        assert_eq!(inject::tear_now(), None);

        inject::AT_WRITE.store(0, Ordering::Relaxed);
    }
}
