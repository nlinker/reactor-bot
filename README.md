# reactor-bot

A BWAPI bot that defines its strategy in async notation. The example is
the 4pool rush. The bot is able to win against built-in AI on the 4-player
medium maps (e.g. Andromeda or Jade).

<video src="demo/Screen%20Recording%202026-12-06%20144352.mp4" controls width="640"></video>

## Prerequisites

- Windows x64 for the tooling, the game runs as a 32-bit process
- Rust with the `i686-pc-windows-msvc` target:
  `rustup target add i686-pc-windows-msvc`
- A sibling checkout of [bwapi-rs](https://github.com/RnDome/bwapi-rs)
  beside this repo (`../bwapi-rs`), the bindings are a path dependency.
  See `Cargo.toml`:
  ```toml
  [dependencies]
  bwapi = { path = "../bwapi-rs/crates/bwapi" }
  ```
- A StarCraft: Brood War 1.16.1 dir beside the workspace, expected
  at `./bw_stuff/scbw` (override with `--scbw <path>` or `SCBW_DIR` env variable).
  The game itself: <https://davechurchill.ca/starcraft/files/Starcraft_1161.zip>
- The bot's own tree in `bw_stuff`, nothing is copied into the game
  install, except the maps, which are (lazily) copied.
- (Optional) nightly rustfmt only, for `cargo +nightly fmt --all`:
  `rustup toolchain install nightly`

So the expected file structure is:
  ```
  bwapi-rs/              (cloned from https://github.com/nlinker/bwapi-rs)
    ...
  reactor-bot/           (cloned this https://github.com/nlinker/reactor-bot)
    bw_stuff/
      bwapi-data/
        BWAPI.dll        (4.4.0)
        bwapi.ini        (ai, map, race, seed_override)
        ai/              (the bot DLL lands here on cargo run)
      maps/              (the maps source, on first deploy is copied from)
      scbw/              (the game copy, or supply --scbw <path> option)
        bwapi-data/
        maps/            (the map= line of bwapi.ini resolves here)
        broodwar.mpq
        patch_rt.mpq
        starcraft.mpq
        storm.dll
        StarCraft.exe
        ...
      bwheadless.exe     (launcher, from https://github.com/tscmoo/bwheadless)      
  ```


## Run a match

```
cargo run
```

This builds the bot DLL (i686), copies it into `bw_stuff/bwapi-data/ai` and launches the game through bwheadless with
absolute paths: `--installpath bw_stuff` tells BWAPI to read `bw_stuff/bwapi-data/bwapi.ini` and resolve its `ai=` and
`map=` lines there. 

A visible window shows the overlay. The bot's logs land in `bw_stuff/bwapi-data/`. Set `seed_override` in
`bw_stuff/bwapi-data/bwapi.ini` to replay a match. Every match start prints to the log the random seed it runs on.
