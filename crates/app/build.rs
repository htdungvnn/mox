//! Embeds the application icon into Windows executables.
//!
//! On other platforms this is a no-op: macOS and Linux read the icon from the
//! bundle/desktop entry instead (see `assets/icons/`).

fn main() {
    println!("cargo:rerun-if-changed=../../assets/icons/windows/AppIcon.ico");
    println!("cargo:rerun-if-changed=app.rc");

    if std::env::var("CARGO_CFG_WINDOWS").is_ok() {
        let _ = embed_resource::compile("app.rc", embed_resource::NONE);
    }
}
