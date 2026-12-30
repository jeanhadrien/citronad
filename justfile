# Project tasks. `just` lists them; `just <task> [args]` runs one.
# Install once: `winget install Casey.Just` (or `cargo install just`).
# Recipes run in PowerShell 7 on Windows and bash elsewhere.

set windows-shell := ["pwsh.exe", "-NoLogo", "-NoProfile", "-Command"]
set shell := ["bash", "-euo", "pipefail", "-c"]

# A `.env` in the repo root (or any ancestor of where `just` runs) is loaded
# into the environment of every recipe and of the processes it starts, whatever
# shell you typed `just` in. Variables already set in your shell win unless
# `set dotenv-override := true` is added. Keys: `.env.example`.
set dotenv-load := true

# Each Windows recipe line is its own pwsh -Command. Env a child process must
# see belongs in an [env] attribute, not an assignment earlier in the recipe:
# a split line would otherwise launch without it.

prod_manager := "https://server-manager.citron.ad/"
# `play` defaults; set the env var beforehand (shell or `.env`) to override (0 = no simulated ping).
sim_latency := env("CITRONAD_SIM_LATENCY_MS", "20")
local_config := env("SERVER_CONFIG", "crates/server/config/local.toml")
# Tick rate of the session, the server and the client alike (they must agree); `CITRONAD_TICK_HZ=60 just play`.
tick_hz := env("CITRONAD_TICK_HZ", "120")
# The client's saved settings; same lookup as `crates/client/src/config.rs`.
client_settings := env("CITRONAD_CONFIG_FILE", config_directory() / "citronad" / "client.json")
# `audio-placeholders`: ffmpeg flags (deterministic output), output formats, target folder.
audio := "crates/client/assets/audio"
ff := "ffmpeg -y -v error -nostdin"
wav := "-fflags +bitexact -flags +bitexact -ac 1 -ar 44100 -c:a pcm_s16le"
ogg := "-fflags +bitexact -flags +bitexact -ac 1 -ar 48000 -c:a libvorbis -q:a 3"

# List the tasks
default:
    @just --list

# --- play ------------------------------------------------------------------

# Server and client export telemetry to local SigNoz when it is there (scripts/with-otel.*;
# the client reuses the server's forward).
# Server + bots + a client that joins by itself with a simulated 20 ms RTT; profile: dev | release
[env("CITRONAD_AUTOCONNECT", "127.0.0.1:5000")]
[env("CITRONAD_SIM_LATENCY_MS", sim_latency)]
[env("CITRONAD_TICK_HZ", tick_hz)]
[env("SERVER_CONFIG", local_config)]
[group('play')]
[windows]
play profile="dev":
    @Start-Process pwsh '-NoExit', '-Command', "`$Host.UI.RawUI.WindowTitle = 'citronad-server'; ./scripts/with-otel.ps1 cargo run {{ if lowercase(profile) == "release" { "--release" } else if lowercase(profile) == "dev" { "" } else { error("profile is dev or release") } }} -p citronad-server"; \
    Start-Process pwsh '-NoExit', '-Command', "`$Host.UI.RawUI.WindowTitle = 'citronad-client'; `$env:CITRONAD_OTEL_REUSE = '1'; {{ if lowercase(profile) == "dev" { "`$env:RUSTC_BOOTSTRAP = '1'; `$env:RUSTFLAGS = '-Zshare-generics=no'; `$env:CARGO_TARGET_DIR = 'target/dyn'; " } else { "" } }}./scripts/with-otel.ps1 cargo run {{ if lowercase(profile) == "release" { "--release --features workbench" } else if lowercase(profile) == "dev" { "--features 'dev,workbench'" } else { error("profile is dev or release") } }} -p citronad-client"; \
    Write-Host 'Server and client launched (simulated RTT {{ sim_latency }} ms). Close both windows to stop.'

# Server and client export telemetry to local SigNoz when it is there (scripts/with-otel.*;
# the client reuses the server's forward).
# Server + bots + a client that joins by itself with a simulated 20 ms RTT; profile: dev | release
[env("CITRONAD_AUTOCONNECT", "127.0.0.1:5000")]
[env("CITRONAD_SIM_LATENCY_MS", sim_latency)]
[env("CITRONAD_TICK_HZ", tick_hz)]
[env("SERVER_CONFIG", local_config)]
[group('play')]
[unix]
play profile="dev":
    #!/usr/bin/env bash
    set -euo pipefail
    scripts/with-otel.sh cargo run {{ if lowercase(profile) == "release" { "--release" } else if lowercase(profile) == "dev" { "" } else { error("profile is dev or release") } }} -p citronad-server &
    server_pid=$!
    trap 'kill "$server_pid" 2>/dev/null || true' EXIT INT TERM
    echo "Server and client launching (simulated RTT {{ sim_latency }} ms). Close the client to stop."
    # The client keeps retrying until the server is up, so no sleep is needed.
    CITRONAD_OTEL_REUSE=1 scripts/with-otel.sh cargo run {{ if lowercase(profile) == "release" { "--release --features workbench" } else if lowercase(profile) == "dev" { "--features dev,workbench" } else { error("profile is dev or release") } }} -p citronad-client

# Local server on the PUBLIC prod lobby (advertises 127.0.0.1) + a client on it
[env("ADVERTISED_HOST", "127.0.0.1")]
[env("ALLOW_LOOPBACK_ANNOUNCE", "1")]
[env("MANAGER_URL", "https://server-manager.citron.ad/")]
[env("CITRONAD_BOT_DEBUG", "1")]
[group('play')]
[windows]
dev-cloud $SERVER_CONFIG="crates/server/config/dev-cloud.toml":
    @Write-Host 'Starting server from {{ SERVER_CONFIG }} against {{ prod_manager }}'; \
    Start-Process pwsh '-NoExit', '-Command', "`$Host.UI.RawUI.WindowTitle = 'citronad-server (cloud)'; ./scripts/with-otel.ps1 cargo run -p citronad-server"; \
    Write-Host 'Waiting for registration...'; Start-Sleep 8; \
    Write-Host 'Current rooms:'; curl.exe -s '{{ prod_manager }}api/rooms'; Write-Host ''; \
    Write-Host 'Starting client against the same manager. Server browser, Refresh, Connect.'; \
    Write-Host 'NOTE: this advertises 127.0.0.1:5000 on a PUBLIC list. Ctrl-C the server window when done.'; \
    Start-Process pwsh '-NoExit', '-Command', "`$Host.UI.RawUI.WindowTitle = 'citronad-client (cloud)'; cargo run -p citronad-client"

# Local server on the PUBLIC prod lobby (advertises 127.0.0.1) + a client on it
[env("ADVERTISED_HOST", "127.0.0.1")]
[env("ALLOW_LOOPBACK_ANNOUNCE", "1")]
[env("MANAGER_URL", "https://server-manager.citron.ad/")]
[env("CITRONAD_BOT_DEBUG", "1")]
[group('play')]
[unix]
dev-cloud $SERVER_CONFIG="crates/server/config/dev-cloud.toml":
    #!/usr/bin/env bash
    set -euo pipefail
    echo "Starting server from {{ SERVER_CONFIG }} against {{ prod_manager }}"
    scripts/with-otel.sh cargo run -p citronad-server &
    server_pid=$!
    trap 'kill "$server_pid" 2>/dev/null || true' EXIT INT TERM
    echo "Waiting for registration..."; sleep 8
    echo "Current rooms:"; curl -s '{{ prod_manager }}api/rooms'; echo
    echo "NOTE: this advertises 127.0.0.1:5000 on a PUBLIC list. Close the client to stop both."
    cargo run -p citronad-client

# Headless server (official config unless SERVER_CONFIG is set)
[group('play')]
server *args:
    cargo run -p citronad-server {{ args }}

# Windows: Bevy as a DLL needs generic sharing off (else rust-lld/link.exe: undefined `anon.*.llvm.*`);
# -Z needs RUSTC_BOOTSTRAP on stable. Own target dir so the changed RUSTFLAGS don't rebuild `target/`.
# Desktop client (dev feature: Bevy as a DLL for faster rebuilds)
[env("RUSTC_BOOTSTRAP", "1")]
[env("RUSTFLAGS", "-Zshare-generics=no")]
[env("CARGO_TARGET_DIR", "target/dyn")]
[group('play')]
client *args:
    cargo run -p citronad-client --features dev,workbench {{ args }}

# Forget the client's saved settings (next launch is a new player); keeps one .bak copy
[group('play')]
[windows]
reset-settings:
    @if (Test-Path '{{ client_settings }}') { Move-Item -Force '{{ client_settings }}' '{{ client_settings }}.bak'; Write-Host 'Settings moved to {{ client_settings }}.bak' } else { Write-Host 'No saved settings at {{ client_settings }}' }

# Forget the client's saved settings (next launch is a new player); keeps one .bak copy
[group('play')]
[unix]
reset-settings:
    @if [ -f '{{ client_settings }}' ]; then mv -f '{{ client_settings }}' '{{ client_settings }}.bak'; echo 'Settings moved to {{ client_settings }}.bak'; else echo 'No saved settings at {{ client_settings }}'; fi

# Lobby service on :3001
[group('play')]
[working-directory('server-manager')]
lobby:
    bun run dev

# --- check -----------------------------------------------------------------

# What CI checks: fmt and clippy (`.github/workflows/lint.yml`)
[group('check')]
lint:
    cargo fmt --all -- --check
    cargo clippy --workspace --all-targets --locked -- -D warnings
    cargo clippy -p citronad-client --features workbench --all-targets --locked -- -D warnings

# Type-check the browser client (needs WASI_SDK_PATH, web/README.md)
[group('check')]
[windows]
check-web:
    ./web/build.ps1 -Check

# Type-check the browser client (needs WASI_SDK_PATH, web/README.md)
[group('check')]
[unix]
check-web:
    CHECK=1 bash web/build.sh

# Format the workspace
[group('check')]
fmt:
    cargo fmt --all

# Every test (nettest included, about 2 min)
[group('check')]
test *args:
    cargo nextest run --workspace {{ args }}

# Sim core tests (fast)
[group('check')]
test-sim *args:
    cargo nextest run -p citronad-shared {{ args }}

# Mechanics and golden traces
[group('check')]
test-lab *args:
    cargo nextest run -p citronad-lab {{ args }}

# Re-bless the lab golden traces after an intended change
[env("LAB_BLESS", "1")]
[group('check')]
bless *args:
    cargo nextest run -p citronad-lab {{ args }}

# Netcode over real UDP (about 2 min; never two at once)
[group('check')]
test-net *args:
    cargo nextest run -p citronad-nettest {{ args }}

# Record a real headless netcode scenario: `just net-scenario cutoff --help`
[group('tools')]
net-scenario *args:
    cargo run -p citronad-nettest --bin net-scenario -- {{ args }}

# --- tools -----------------------------------------------------------------

# New git worktree whose target/ starts from this checkout's build (hardlinks, ~0.1 GB): `just worktree C:\dev\citronad-foo feat/foo`
[group('tools')]
[windows]
worktree path branch:
    ./scripts/new-worktree.ps1 '{{ path }}' -Branch '{{ branch }}'

# Bake the lightcycle (assets/lightcycle_volume.blend) into crates/client/assets/models/lightcycle.glb with Baku (`ba`)
[group('tools')]
[windows]
export-model:
    @$ba = (Get-Command ba -ErrorAction Ignore)?.Source ?? "$env:LOCALAPPDATA\baku\bin\ba.cmd"; \
    New-Item -ItemType Directory -Force crates/client/assets/models | Out-Null; \
    & $ba --session citronad-model-export script --timeout_ms 600000 --root '{{ justfile_directory() }}' scripts/export_model.js; \
    $ok = $LASTEXITCODE; \
    & $ba --session citronad-model-export session.shutdown | Out-Null; \
    exit $ok

# Bake the lightcycle (assets/lightcycle_volume.blend) into crates/client/assets/models/lightcycle.glb with Baku (`ba`)
[group('tools')]
[unix]
export-model:
    #!/usr/bin/env bash
    set -euo pipefail
    mkdir -p crates/client/assets/models
    trap 'ba --session citronad-model-export session.shutdown >/dev/null || true' EXIT
    ba --session citronad-model-export script --timeout_ms 600000 --root "{{ justfile_directory() }}" scripts/export_model.js

# Headless lab runner, release build (e.g. `just lab tournament crates/lab/suites/rounds4.toml --quick`)
[group('tools')]
lab *args:
    cargo run --release -p citronad-lab -- {{ args }}

# Benchmark a bench file (crates/perf/benches), upload to Bencher: `just perf ffa [--only lab,server] [--set riders=32] [--with timing]`
[group('tools')]
perf bench *args:
    cargo run -q -p citronad-perf -- run {{ bench }} {{ args }}

# CPU of full rooms: `just capacity [run [PLAN] [--server HOST:PORT]]`, or `serve --server-bin PATH` on the server machine
[group('tools')]
capacity *args="run":
    cargo run -q -p citronad-perf -- capacity {{ args }}

# One profiled run, captures in target/perf/<run>/: `just profile ffa --only server --with samply|tracy`
[group('tools')]
profile bench *args:
    cargo run -q -p citronad-perf -- profile {{ bench }} {{ args }}

# Browser client into web/dist (args go to web/build.ps1, e.g. -CargoProfile release)
[group('tools')]
[windows]
web *args:
    & ./web/build.ps1 {{ args }}

# Browser client into web/dist (CARGO_PROFILE=release to iterate)
[group('tools')]
[unix]
web:
    bash web/build.sh

# Placeholder sounds -> crates/client/assets/audio (needs ffmpeg: `winget install Gyan.FFmpeg`). Outputs are committed.
[group('tools')]
audio-placeholders: _audio-dirs
    # --- sfx: one-shots, mono 16-bit 44.1 kHz ---
    {{ ff }} -f lavfi -i 'aevalsrc=0.6*sin(2*PI*(1200*t-833*t*t)):d=0.6:s=44100' -f lavfi -i 'anoisesrc=d=0.6:c=white:r=44100:a=0.5:seed=1' -filter_complex '[1:a]afade=t=out:st=0:d=0.25[n];[0:a][n]amix=inputs=2:duration=first:normalize=0,lowpass=f=6000,afade=t=out:st=0.4:d=0.2,volume=0.8' {{ wav }} {{ audio }}/sfx/derez.wav
    {{ ff }} -f lavfi -i 'aevalsrc=0.6*sin(2*PI*(200*t+1200*t*t)):d=0.5:s=44100' -af 'afade=t=in:d=0.05,afade=t=out:st=0.4:d=0.1' {{ wav }} {{ audio }}/sfx/rezz.wav
    {{ ff }} -f lavfi -i 'aevalsrc=0.7*sin(2*PI*2500*t)*exp(-t*300):d=0.015:s=44100' {{ wav }} {{ audio }}/sfx/click.wav
    {{ ff }} -f lavfi -i 'aevalsrc=0.7*sin(2*PI*1000*t):d=0.06:s=44100' -af 'afade=t=in:d=0.005,afade=t=out:st=0.04:d=0.02' {{ wav }} {{ audio }}/sfx/tick.wav
    {{ ff }} -f lavfi -i 'aevalsrc=0.4*(sin(2*PI*880*t)+0.4*sin(2*PI*2217*t))*exp(-t*8):d=0.4:s=44100' {{ wav }} {{ audio }}/sfx/chime.wav
    {{ ff }} -f lavfi -i 'anoisesrc=d=0.3:c=pink:r=44100:a=0.9:seed=2' -af 'bandpass=f=1500:width_type=h:w=1500,afade=t=in:d=0.2,afade=t=out:st=0.2:d=0.1,volume=4' {{ wav }} {{ audio }}/sfx/whoosh.wav
    {{ ff }} -f lavfi -i 'aevalsrc=0.7*(gt(sin(2*PI*110*t)\,0)-0.5)*2:d=0.2:s=44100' -af 'lowpass=f=3000,afade=t=in:d=0.005,afade=t=out:st=0.17:d=0.03' {{ wav }} {{ audio }}/sfx/buzz.wav
    {{ ff }} -f lavfi -i 'aevalsrc=0.7*sin(2*PI*1500*t):d=0.08:s=44100' -af 'afade=t=in:d=0.005,afade=t=out:st=0.06:d=0.02' {{ wav }} {{ audio }}/sfx/beep.wav
    # --- ui ---
    {{ ff }} -f lavfi -i 'aevalsrc=0.6*sin(2*PI*2400*t):d=0.03:s=44100' -af 'afade=t=in:d=0.003,afade=t=out:st=0.02:d=0.01' {{ wav }} {{ audio }}/ui/blip.wav
    # --- engine: 1 s loops. engine and squeal hold whole cycles; the grind noise gets 10 ms fades ---
    {{ ff }} -f lavfi -i 'aevalsrc=0.3*(sin(2*PI*55*t)+0.5*sin(2*PI*110*t)+0.33*sin(2*PI*165*t)+0.25*sin(2*PI*220*t)+0.2*sin(2*PI*275*t)):d=1:s=44100' {{ wav }} {{ audio }}/engine/engine.wav
    {{ ff }} -f lavfi -i 'anoisesrc=d=1:c=pink:r=44100:a=0.9:seed=3' -af 'bandpass=f=2500:width_type=h:w=2000,volume=3,afade=t=in:d=0.01,afade=t=out:st=0.99:d=0.01' {{ wav }} {{ audio }}/engine/grind.wav
    {{ ff }} -f lavfi -i 'aevalsrc=0.4*sin(2*PI*2200*t+8*sin(2*PI*5*t)):d=1:s=44100' {{ wav }} {{ audio }}/engine/squeal.wav
    # --- music: 8 s = 4 bars at 120 bpm, 48 kHz ogg. Stem pitches are multiples of 1/8 Hz, so the loop closes ---
    {{ ff }} -f lavfi -i 'aevalsrc=0.15*(sin(2*PI*220*t)+sin(2*PI*262.5*t)+sin(2*PI*330*t)):d=8:s=48000' {{ ogg }} {{ audio }}/music/grid/bed.ogg
    {{ ff }} -f lavfi -i 'aevalsrc=0.5*sin(2*PI*110*t)*(1-exp(-mod(t\,0.25)*500))*exp(-mod(t\,0.25)*10):d=8:s=48000' {{ ogg }} {{ audio }}/music/grid/pulse.ogg
    {{ ff }} -f lavfi -i 'aevalsrc=0.8*sin(2*PI*(45*mod(t\,0.5)+3.5*(1-exp(-30*mod(t\,0.5)))))*exp(-mod(t\,0.5)*9):d=8:s=48000' {{ ogg }} {{ audio }}/music/grid/drums.ogg
    {{ ff }} -f lavfi -i 'aevalsrc=0.25*sin(2*PI*440*if(lt(mod(t\,0.5)\,0.125)\,1\,if(lt(mod(t\,0.5)\,0.25)\,1.189\,if(lt(mod(t\,0.5)\,0.375)\,1.498\,2)))*t)*(1-exp(-mod(t\,0.125)*400))*exp(-mod(t\,0.125)*14):d=8:s=48000' {{ ogg }} {{ audio }}/music/grid/peak.ogg
    # --- stingers ---
    {{ ff }} -f lavfi -i 'anoisesrc=d=3:c=white:r=48000:a=0.8:seed=4' -af 'bandpass=f=2000:width_type=h:w=3000,afade=t=in:d=2.8:curve=exp,afade=t=out:st=2.9:d=0.1' {{ ogg }} {{ audio }}/music/grid/riser.ogg
    {{ ff }} -f lavfi -i 'aevalsrc=0.55*sin(2*PI*(60*t+4*(1-exp(-25*t))))*exp(-t*5)+0.2*sin(2*PI*880*t)*exp(-t*12):d=1.2:s=48000' -af 'afade=t=out:st=1.0:d=0.2' {{ ogg }} {{ audio }}/music/grid/go.ogg
    {{ ff }} -f lavfi -i 'aevalsrc=0.5*sin(2*PI*(523*t+261*(t-0.25)*gt(t\,0.25)))*exp(-t*3):d=1.2:s=48000' -af 'afade=t=in:d=0.005,afade=t=out:st=1.0:d=0.2' {{ ogg }} {{ audio }}/music/grid/win.ogg
    {{ ff }} -f lavfi -i 'aevalsrc=0.5*sin(2*PI*(523*t-131*(t-0.25)*gt(t\,0.25)))*exp(-t*3):d=1.2:s=48000' -af 'afade=t=in:d=0.005,afade=t=out:st=1.0:d=0.2' {{ ogg }} {{ audio }}/music/grid/lose.ogg

[private]
[windows]
_audio-dirs:
    New-Item -ItemType Directory -Force {{ audio }}/sfx, {{ audio }}/ui, {{ audio }}/engine, {{ audio }}/music/grid | Out-Null

[private]
[unix]
_audio-dirs:
    mkdir -p {{ audio }}/sfx {{ audio }}/ui {{ audio }}/engine {{ audio }}/music/grid
