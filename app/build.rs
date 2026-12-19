//! On Linux, CEF's `libcef.so` is linked in and sits beside the executables, so
//! they look for it there rather than in the system's library path, and the
//! browser exports the one libdbus function it stands in for.

fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("linux") {
        println!("cargo:rustc-link-arg-bins=-Wl,-rpath,$ORIGIN");
        // libcef is to find Orbit's own copy of this libdbus function before
        // libdbus's: see `keyring::rename`.
        println!(
            "cargo:rustc-link-arg-bin=orbit-browser=-Wl,--export-dynamic-symbol=dbus_message_iter_append_basic"
        );
    }
}
