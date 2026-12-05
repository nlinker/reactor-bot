//! Launches a match through bwheadless against an untouched StarCraft
//! install: the game tree is only read, everything the bot needs lives
//! in `bw_stuff` - the BWAPI.dll, the `bwapi.ini`, the bot DLL - and
//! `--installpath` points BWAPI there.

use std::{
    env, fs,
    path::{Path, PathBuf},
    process::{Command, ExitCode},
};

/// The StarCraft copy inside the bot's own tree, relative to the crate
/// root. Read only: nothing is ever copied into it. Override with
/// `--scbw <path>` or `SCBW_DIR`.
const DEFAULT_SCBW: &str = "./bw_stuff/scbw";

/// The bot's own tree: BWAPI.dll, bwapi-data, maps.
const BW_STUFF: &str = "bw_stuff";

fn main() -> ExitCode {
    if let Err(msg) = run() {
        eprintln!("launch: {msg}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

fn run() -> Result<(), String> {
    let scbw = scbw_dir()?;
    let bundle = Path::new(env!("CARGO_MANIFEST_DIR")).join(BW_STUFF);
    if !bundle.is_dir() {
        return Err(format!("bundled {BW_STUFF} not found: {}", bundle.display()));
    }

    // The one copy the run makes: the fresh bot DLL into our own
    // bwapi-data/ai, where the `ai=` line of bwapi.ini expects it.
    let ai_dir = bundle.join("bwapi-data").join("ai");
    fs::create_dir_all(&ai_dir).map_err(|e| format!("cannot create {}: {e}", ai_dir.display()))?;
    let dll = find_bot_dll()?;
    // Deployed under the package name: cargo names the artifact with `_`,
    // the bot is known with `-`.
    let bot = ai_dir.join(format!("{}.dll", env!("CARGO_PKG_NAME")));
    fs::copy(&dll, &bot).map_err(|e| format!("cannot copy {} to {}: {e}", dll.display(), bot.display()))?;
    println!("bot: {} -> {}", dll.display(), bot.display());

    println!();
    run_game(&scbw, &bundle)
}

/// Launches the game through bwheadless: every path absolute, the game
/// tree untouched. `--installpath` is the key: BWAPI locates its
/// `bwapi-data/bwapi.ini` - and resolves the `ai=`, `map=` lines in it -
/// against that path, so it points at `bw_stuff`, not at the install.
/// The working directory is `bw_stuff` too, so the bot's own logs land
/// beside its `bwapi-data`. `--headful` keeps the window visible for the
/// bot overlay.
fn run_game(scbw: &Path, bundle: &Path) -> Result<(), String> {
    let exe = scbw.join("StarCraft.exe");
    if !exe.is_file() {
        return Err(format!("StarCraft.exe not found: {}", exe.display()));
    }
    let bwapi = bundle.join("bwapi-data").join("BWAPI.dll");
    let bwheadless = bundle.join("bwheadless.exe");
    let ini = bundle.join("bwapi-data").join("bwapi.ini");
    let status = Command::new(&bwheadless)
        // BWAPI locates its bwapi.ini from the StarCraft.exe image, not
        // from --installpath: without this it looks in scbw/bwapi-data
        // and falls back to every default. BWAPI_CONFIG_INI overrides.
        .env("BWAPI_CONFIG_INI", &ini)
        .current_dir(bundle)
        .arg("--headful")
        .arg("-e")
        .arg(&exe)
        .arg("-l")
        .arg(&bwapi)
        .arg("--installpath")
        .arg(bundle)
        .status()
        .map_err(|e| format!("cannot run {}: {e}", bwheadless.display()))?;
    if !status.success() {
        return Err(format!("bwheadless exited with {status}"));
    }
    println!("game: exited");
    Ok(())
}

/// The StarCraft install directory: `--scbw <path>`, else `SCBW_DIR`,
/// else the default beside the workspace.
fn scbw_dir() -> Result<PathBuf, String> {
    let args: Vec<String> = env::args().collect();
    if let Some(pos) = args.iter().position(|a| a == "--scbw") {
        return args
            .get(pos + 1)
            .map(PathBuf::from)
            .ok_or_else(|| "--scbw requires a path".to_string());
    }
    if let Ok(dir) = env::var("SCBW_DIR")
        && !dir.is_empty()
    {
        return Ok(PathBuf::from(dir));
    }
    Ok(Path::new(env!("CARGO_MANIFEST_DIR")).join(DEFAULT_SCBW))
}

/// The freshly built DLL sits next to this executable in the cargo target dir.
fn find_bot_dll() -> Result<PathBuf, String> {
    let exe = env::current_exe().map_err(|e| format!("cannot locate this executable: {e}"))?;
    let dll = exe.parent().map(Path::to_path_buf).unwrap_or_default().join(bot_dll());
    if !dll.is_file() {
        return Err(format!(
            "bot DLL not found next to the launch executable: {}\nrun `cargo build` first",
            dll.display()
        ));
    }
    Ok(dll)
}

/// The cdylib artifact name: the package name with `-` as `_`.
fn bot_dll() -> String {
    format!("{}.dll", env!("CARGO_PKG_NAME").replace('-', "_"))
}
