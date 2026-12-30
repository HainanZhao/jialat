fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows")
        && std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc")
    {
        // The broker needs a desktop and a profile. The same executable
        // doubles as the headless AppContainer worker in service sessions.
        // Avoid initializing host-only Windows libraries before main there.
        println!("cargo:rustc-link-lib=delayimp");
        for library in ["user32", "shell32", "combase", "userenv"] {
            println!("cargo:rustc-link-arg-bin=jialat=/DELAYLOAD:{library}.dll");
        }
    }
}
