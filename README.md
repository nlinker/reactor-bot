# reactor-bot

A BWAPI bot that defines its strategy in async notation. The example is
the 4pool rush. The bot is able to win against built-in AI on the 4-player
medium maps (e.g. Andromeda or Jade).

## Prerequisites

- Windows x64 for the tooling, the game runs as a 32-bit process
- Rust with the `i686-pc-windows-msvc` target:
  `rustup target add i686-pc-windows-msvc`
- A sibling checkout of [bwapi-rs](https://github.com/RnDome/bwapi-rs)
  beside this repo (`../bwapi-rs`), the bindings are a path dependency
- A StarCraft: Brood War 1.16.1 install beside the workspace, expected
  at `../scbw` (override with `--scbw <path>` or `SCBW_DIR`). The game
  itself: <https://davechurchill.ca/starcraft/files/Starcraft_1161.zip>
- The bot's own tree in `bw_stuff`, nothing is copied into the game
  install:
  ```
  bw_stuff/
    bwapi-data/
      BWAPI.dll        (4.4.0)
      bwapi.ini        (ai, map, race, seed_override)
      ai/              (the bot DLL lands here on cargo run)
    maps/              (the map= line of bwapi.ini resolves here)
    scbw/              (the game copy, or supply --scbw <path> option)
      bwapi-data/
      maps/
      broodwar.mpq
      patch_rt.mpq
      starcraft.mpq
      storm.dll
      StarCraft.exe
      ...
    bwheadless.exe     (launcher, from https://github.com/tscmoo/bwheadless)      
  ```
- (Optional) nightly rustfmt only, for `cargo +nightly fmt --all`:
  `rustup toolchain install nightly`

## Run a match

```
cargo run
```

This builds the bot DLL (i686), copies it into `bw_stuff/bwapi-data/ai`
and launches the game through bwheadless with absolute paths:
`--installpath bw_stuff` tells BWAPI to read `bw_stuff/bwapi-data/bwapi.ini`
and resolve its `ai=` and `map=` lines there, so the game install is only
read, never written. A visible window shows the overlay; the bot's logs
land in `bw_stuff/bwapi-data/`. Set `seed_override` in
`bw_stuff/bwapi-data/bwapi.ini` to replay a match; every match start
prints the seed it runs on.
