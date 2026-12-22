//! The bare-metal programs link against the linker script every user-mode program uses, the
//! `link.ld` that `user_mode_runtime` delivers, so the loader finds it inside the image band of
//! the address-space map (a program image has under 896 KiB).
//!
//! The bare-metal targets link with `rust-lld`; the host build links with `cc`. The two
//! drivers take the link flags differently, so each target gets the flags its driver accepts.

fn main() {
    // Only a Linux host gets the arguments for cc; every other target keeps the program layout.
    let linux_host = std::env::var("CARGO_CFG_TARGET_OS").is_ok_and(|os| os == "linux");
    for bin in ["ext4_server_program", "ext4_formatter"] {
        if !linux_host {
            println!("cargo::rustc-link-arg-bin={bin}=-Tlink.ld");
            // Keep `_start` whatever the linker's ENTRY timing, as redoxfs_server does.
            println!("cargo::rustc-link-arg-bin={bin}=-u_start");
            // The kernel's loader wants program headers, not a build-id note.
            println!("cargo::rustc-link-arg-bin={bin}=--build-id=none");
        } else {
            // The host build of a `#![no_main]` program carries its own `_start` from
            // `program_entry!`, so `cc` must omit the startup object that defines a second one.
            println!("cargo::rustc-link-arg-bin={bin}=-nostartfiles");
            // `cc` passes linker options it does not know through `-Wl,`.
            println!("cargo::rustc-link-arg-bin={bin}=-Wl,--build-id=none");
            // A `no_std` host build leaves the references that the precompiled host `core` and
            // `alloc` make to the host runtime (`memcmp`, `_Unwind_Resume`) to the linker.
            println!("cargo::rustc-link-arg-bin={bin}=-lc");
            println!("cargo::rustc-link-arg-bin={bin}=-lgcc_s");
            // The host `alloc` refers to the unwinding personality symbol that `libstd` would
            // supply, and this package never links `libstd`; the host binary is never run, so a
            // zero address satisfies the reference.
            println!("cargo::rustc-link-arg-bin={bin}=-Wl,--defsym=rust_eh_personality=0");
        }
    }
}
