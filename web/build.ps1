#requires -Version 5.1
<#
.SYNOPSIS
  Builds the browser client into web/dist (wasm + JS glue + index.html).

.DESCRIPTION
  1. cargo build --profile $CargoProfile --target wasm32-unknown-unknown
  2. wasm-bindgen --target web   (CLI version must equal the wasm-bindgen crate in Cargo.lock)
  3. wasm-opt -O3                (only with -WasmOpt; see web/README.md)
  4. copy web/index.html and the assets (crates/client/assets: audio, fonts, ui, models)

  One-time setup:
    rustup target add wasm32-unknown-unknown
    cargo install wasm-bindgen-cli --version <version from Cargo.lock> --locked
    npm i -g binaryen            # only for -WasmOpt (or: cargo install wasm-opt)

  Set CITRONAD_MANAGER_URL to bake the lobby URL into the build.
  -Check only type-checks the client for wasm32 (`just check-web`).
#>
param([switch]$WasmOpt, [switch]$Check, [string]$CargoProfile = 'wasm-release')

$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
$dist = Join-Path $PSScriptRoot 'dist'
$name = 'citronad-client'
Set-Location $root

$lockVersion = (Select-String -Path Cargo.lock -Pattern '^name = "wasm-bindgen"$' -Context 0, 1 |
    Select-Object -First 1).Context.PostContext[0] -replace '[^0-9.]', ''
$cliVersion = ((wasm-bindgen --version) -split ' ')[1]
if ($cliVersion -ne $lockVersion) {
    throw "wasm-bindgen CLI is $cliVersion but Cargo.lock has $lockVersion. Run: cargo install wasm-bindgen-cli --version $lockVersion --locked"
}

# Luau is C++: compile it with the WASI SDK, with standard Wasm exceptions.
# crates/script/build.rs links the SDK libraries.
if (-not $env:WASI_SDK_PATH) { throw 'Set WASI_SDK_PATH to a WASI SDK (>= 34), see web/README.md' }
$sdkBin = Join-Path $env:WASI_SDK_PATH 'bin'
$env:CC_wasm32_unknown_unknown = Join-Path $sdkBin 'clang.exe'
$env:CXX_wasm32_unknown_unknown = Join-Path $sdkBin 'clang++.exe'
$env:AR_wasm32_unknown_unknown = Join-Path $sdkBin 'llvm-ar.exe'
$env:CXXSTDLIB_wasm32_unknown_unknown = 'c++'
$env:CFLAGS_wasm32_unknown_unknown = '--target=wasm32-wasip1'
$env:LUAU_CXXFLAGS = '--target=wasm32-wasip1 -fexceptions -fwasm-exceptions -mllvm -wasm-use-legacy-eh=false'

if ($Check) {
    cargo check --target wasm32-unknown-unknown -p citronad-client
    if ($LASTEXITCODE) { throw 'cargo check failed' }
    return
}

cargo build --profile $CargoProfile --target wasm32-unknown-unknown -p citronad-client
if ($LASTEXITCODE) { throw 'cargo build failed' }

if (Test-Path $dist) { Remove-Item $dist -Recurse -Force }
New-Item -ItemType Directory $dist | Out-Null

# Names and producers sections are debugging aids only: 11 MB of the raw wasm.
wasm-bindgen --target web --no-typescript --remove-name-section --remove-producers-section `
    --out-dir $dist --out-name $name `
    "target/wasm32-unknown-unknown/$CargoProfile/$name.wasm"
if ($LASTEXITCODE) { throw 'wasm-bindgen failed' }

$wasm = Join-Path $dist "${name}_bg.wasm"
if ($WasmOpt) {
    # Explicit features: --all-features also enables ones browsers reject
    # (e.g. compact imports). These are what rustc emits by default.
    wasm-opt -O3 --enable-bulk-memory --enable-nontrapping-float-to-int --enable-sign-ext `
        --enable-mutable-globals --enable-multivalue --enable-reference-types -o $wasm $wasm
    if ($LASTEXITCODE) { throw 'wasm-opt failed' }
}

Copy-Item (Join-Path $PSScriptRoot 'index.html') $dist
Copy-Item (Join-Path $PSScriptRoot 'wasi.js') $dist
Copy-Item (Join-Path $root 'assets/logo.png') (Join-Path $dist 'favicon.png')
# Bevy fetches `assets/...` relative to the page.
New-Item -ItemType Directory (Join-Path $dist 'assets') | Out-Null
Copy-Item (Join-Path $root 'crates/client/assets/audio') (Join-Path $dist 'assets') -Recurse
Copy-Item (Join-Path $root 'crates/client/assets/fonts') (Join-Path $dist 'assets') -Recurse
Copy-Item (Join-Path $root 'crates/client/assets/ui') (Join-Path $dist 'assets') -Recurse
Copy-Item (Join-Path $root 'crates/client/assets/models') (Join-Path $dist 'assets') -Recurse
$cname = Join-Path $PSScriptRoot 'CNAME'
if (Test-Path $cname) { Copy-Item $cname $dist }
$size = (Get-Item $wasm).Length
"{0}: {1:N1} MB raw" -f (Split-Path $wasm -Leaf), ($size / 1MB)
