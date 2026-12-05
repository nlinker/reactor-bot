# reactor-bot

A BWAPI bot that defines its strategy in async notation. The example is
the 4pool rush.

## Prerequisites

- Windows x64 for the tooling, the game runs as a 32-bit process
- Rust with the `i686-pc-windows-msvc` target:
  `rustup target add i686-pc-windows-msvc`
- Nightly rustfmt only, for `cargo +nightly fmt --all`:
  `rustup toolchain install nightly`
- A sibling checkout of [bwapi-rs](https://github.com/RnDome/bwapi-rs)
  beside this repo (`../bwapi-rs`), the bindings are a path dependency
- A StarCraft: Brood War 1.16.1 install laid out as `bw_stuff/scbw`
  (StarCraft.exe, bwheadless.exe, BWAPI.dll, `bwapi-data/bwapi.ini`),
  maps under `bw_stuff/scbw/maps`. The game itself:
  <https://davechurchill.ca/starcraft/files/Starcraft_1161.zip>

## Run a match

```
cargo run
```

This builds the bot DLL (i686), deploys it into the game tree, seeds the
match and launches it through bwheadless. A visible window shows the
overlay; logs land in `bw_stuff/scbw/bwapi-data/`. Set `seed_override`
in `bw_stuff/bwapi.ini` to replay a match; every match start prints the
seed it runs on.
