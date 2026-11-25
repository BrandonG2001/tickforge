//! Build script: embeds the application icon into the Windows executable.
//!
//! Cargo runs `build.rs` before compiling the crate (a bit like a `setup.py` hook). Linux ELF
//! binaries have no icon resource, so there the window icon set in `main.rs` is used instead.

fn main() -> std::io::Result<()> {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    // Build scripts run on the host, so check the *target* OS (this also handles
    // cross-compiling to Windows from Linux).
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        winresource::WindowsResource::new()
            .set_icon("assets/icon.ico")
            .compile()?;
    }
    Ok(())
}
