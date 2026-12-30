//! Embeds `assets/logo.png` as the Windows executable icon.
#![allow(clippy::print_stdout)] // cargo reads build directives from stdout

fn main() {
    println!("cargo:rerun-if-changed=../../assets/logo.png");
    #[cfg(windows)]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        embed_windows_icon();
    }
}

#[cfg(windows)]
fn embed_windows_icon() {
    use std::path::PathBuf;

    let Ok(out_dir) = std::env::var("OUT_DIR") else {
        return;
    };
    let logo = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/logo.png");
    let Ok(img) = image::open(&logo) else {
        println!("cargo:warning=could not open {}", logo.display());
        return;
    };
    // ICO format caps frame dimensions at 256x256.
    let resized = img.resize_exact(256, 256, image::imageops::FilterType::Lanczos3);
    let ico = PathBuf::from(out_dir).join("citronad.ico");
    if let Err(err) = resized.save(&ico) {
        println!("cargo:warning=could not write {}: {err}", ico.display());
        return;
    }
    let mut res = winresource::WindowsResource::new();
    res.set_icon(&ico.to_string_lossy());
    if let Err(err) = res.compile() {
        println!("cargo:warning=winresource failed: {err}");
    }
}
