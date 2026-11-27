//! Embeds the icon, version information and application manifest into the Windows executable.

fn main() {
    println!("cargo:rerun-if-changed=assets/glint.rc");
    println!("cargo:rerun-if-changed=assets/glint.ico");
    println!("cargo:rerun-if-changed=assets/glint.manifest");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        // The app still works without resources (it sets DPI awareness at run time too), so a
        // missing resource compiler is a warning rather than a failed build.
        if let Err(e) = embed_resource::compile("assets/glint.rc", embed_resource::NONE).manifest_optional() {
            println!("cargo:warning=building without icon and manifest: {e}");
        }
    }
}
