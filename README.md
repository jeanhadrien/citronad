<div align="center">

<img src="docs/media/menu.png" alt="Citronad main menu" width="720">

**Modernized tron-inspired classic, with strong pvp bias.**

A multiplayer arena game written in Rust, with bots, ranked matches and a browser version.

[![Play now](https://img.shields.io/badge/▶_PLAY_NOW-in_your_browser-ffef5a?style=for-the-badge&labelColor=000000)](https://play.citron.ad)
[![Download](https://img.shields.io/github/v/release/jeanhadrien/citronad?style=for-the-badge&label=⬇%20Windows&labelColor=000000&color=2a9d9d)](https://github.com/jeanhadrien/citronad/releases/latest)
[![Discord](https://img.shields.io/badge/Discord-join-5865F2?style=for-the-badge&logo=discord&logoColor=white&labelColor=000000)](https://discord.com/invite/3YZrzpSwyd)

[![Lint](https://github.com/jeanhadrien/citronad/actions/workflows/lint.yml/badge.svg)](https://github.com/jeanhadrien/citronad/actions/workflows/lint.yml)
[![License](https://img.shields.io/badge/license-Apache--2.0-blue)](LICENSE)
[![Bevy](https://img.shields.io/badge/Bevy-0.19-232326)](https://bevyengine.org)

<img src="docs/media/game.png" alt="A round against five bots" width="720">

</div>

## Play

- **Browser:** [play.citron.ad](https://play.citron.ad). Needs a browser with
  WebTransport: Chrome, Edge, Firefox 125+ or Safari 26.4+.
- **Windows:** download the zip from the
  [latest release](https://github.com/jeanhadrien/citronad/releases/latest),
  unzip it and run `citronad-client.exe`.

## Community

Join the [Discord](https://discord.com/invite/3YZrzpSwyd) to play with people, get updates, report bugs,
send feedback or just talk :D 

## Build it yourself

You need:

- [Rust](https://rustup.rs) (stable; `rust-toolchain.toml` installs clippy and rustfmt).
- [just](https://github.com/casey/just), the task runner: `cargo install --locked just`.
- [cargo-nextest](https://nexte.st) for the tests: `cargo install --locked cargo-nextest`.
- **Windows:** the Visual Studio C++ build tools, and PowerShell 7 (`pwsh`)
  because the `just` recipes run in it.
- **Linux:** Bevy's
  [system dependencies](https://github.com/bevyengine/bevy/blob/main/docs/linux_dependencies.md)
  (ALSA, udev, X11/Wayland).

Then:

```sh
git clone https://github.com/jeanhadrien/citronad
cd citronad
just play     # a local server with bots, and a client that joins it
just          # lists every task
```

The first build takes a while: Bevy is compiled once with full optimisation.

## Docs

The [`docs/`](docs) folder has the game rules ([`docs/specs`](docs/specs)) and
the guides to run, build and release the game ([`docs/guides`](docs/guides)).
Start with [`docs/guides/run.md`](docs/guides/run.md).

> [!WARNING]
> The game changes fast and the docs don't always keep up. When they disagree,
> the code wins.

## About

This is a personal project that helps me :
- learn agentic coding (vibecoding with clankers you'd say)
- apply observability stacks as a portfolio for my job (later)

I hope to make it a successful, modern successor to Armagetron with new features.

## Credits

Citronad is ~~a copy of~~ inspired by
[Armagetron Advanced](https://gitlab.com/armagetronad/armagetronad), the
open-source lightcycle game!

## License

[Apache-2.0](LICENSE)
