fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("android") {
        // Jolt is a static archive. Resolve the NDK runtime here, and fail
        // during linking if any symbol would be missing at System.loadLibrary.
        for arg in ["-lc++_static", "-lc++abi", "-Wl,--no-undefined"] {
            println!("cargo:rustc-link-arg-cdylib={arg}");
        }
    }
}
