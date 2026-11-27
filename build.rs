//! Embeds the icon, version information and application manifest into the Windows executable.

fn main() {
    println!("cargo:rerun-if-changed=assets/cropmark.rc");
    println!("cargo:rerun-if-changed=assets/cropmark.ico");
    println!("cargo:rerun-if-changed=assets/cropmark.manifest");
    // Stamp automated builds with their run number so the update check can tell rebuilds apart.
    println!("cargo:rerun-if-env-changed=GITHUB_RUN_NUMBER");
    let build = std::env::var("GITHUB_RUN_NUMBER").ok().filter(|v| v.chars().all(|c| c.is_ascii_digit()) && !v.is_empty());
    println!("cargo:rustc-env=CROPMARK_BUILD={}", build.unwrap_or_else(|| "0".into()));
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        // The app still works without resources (it sets DPI awareness at run time too), so a
        // missing resource compiler is a warning rather than a failed build.
        if let Err(e) = embed_resource::compile("assets/cropmark.rc", embed_resource::NONE).manifest_optional() {
            println!("cargo:warning=building without icon and manifest: {e}");
        }
    }
}
