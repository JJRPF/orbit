//! On Linux, CEF's `libcef.so` is linked in and sits beside the executables, so
//! they look for it there rather than in the system's library path.

fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("linux") {
        println!("cargo:rustc-link-arg-bins=-Wl,-rpath,$ORIGIN");
    }
}
