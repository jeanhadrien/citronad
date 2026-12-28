//! Links the WASI SDK runtime Luau needs in the browser build. Here rather
//! than in `RUSTFLAGS`, which would replace the ones in `.cargo/config.toml`.

use std::env;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=WASI_SDK_PATH");
    let arch = env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_default();
    let os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if arch != "wasm32" || os != "unknown" {
        return;
    }
    // Without it, `check` still works; only the final link needs the libraries.
    let Ok(sdk) = env::var("WASI_SDK_PATH") else {
        println!("cargo:warning=WASI_SDK_PATH is not set: the wasm link will fail");
        return;
    };
    let lib = format!("{sdk}/share/wasi-sysroot/lib/wasm32-wasip1");
    println!("cargo:rustc-link-search=native={lib}/eh");
    println!("cargo:rustc-link-search=native={lib}");
    for name in ["c++abi", "unwind", "wasi-emulated-process-clocks", "c"] {
        println!("cargo:rustc-link-lib=static={name}");
    }
}
