//! Launches a match through bwheadless: the game tree is only read,
//! everything the bot needs lives in `bw_stuff` - the BWAPI.dll, the
//! `bwapi.ini`, the bot DLL, the maps. BWAPI is steered to the ini with
//! the `BWAPI_CONFIG_INI` environment variable (see `run_game`).

use std::{
    env, fs,
    path::{Path, PathBuf},
    process::{Command, ExitCode},
};

/// The StarCraft copy inside the bot's own tree, relative to the crate
/// root. Read-only except `maps`, which `sync_maps` fills. Override with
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

    // The fresh bot DLL goes into our own bwapi-data/ai, where the
    // `ai=` line of bwapi.ini expects it.
    let ai_dir = bundle.join("bwapi-data").join("ai");
    fs::create_dir_all(&ai_dir).map_err(|e| format!("cannot create {}: {e}", ai_dir.display()))?;
    let dll = find_bot_dll()?;
    // Deployed under the package name: cargo names the artifact with `_`,
    // the bot is known with `-`.
    let bot = ai_dir.join(format!("{}.dll", env!("CARGO_PKG_NAME")));
    fs::copy(&dll, &bot).map_err(|e| format!("cannot copy {} to {}: {e}", dll.display(), bot.display()))?;
    println!("bot: {} -> {}", dll.display(), bot.display());

    // BWAPI resolves the `map=` line against the StarCraft.exe directory
    // (`AutoMenuManager::interceptFindFirstFile`), not against the working
    // directory, so the maps must exist under the game's own `maps`.
    sync_maps(&bundle, &scbw)?;

    println!();
    run_game(&scbw, &bundle)
}

/// Launches the game through bwheadless, every path absolute. The key is
/// `BWAPI_CONFIG_INI`: BWAPI locates its bwapi.ini from the game process
/// image, so without the variable it would miss `scbw/bwapi-data` and
/// fall back to every default. `--installpath` only feeds the registry
/// `InstallPath` that storm queries. The working directory is `bw_stuff`:
/// the relative `ai=` resolves against it, and the bot's logs land beside
/// its `bwapi-data`. `--headful` keeps the window visible for the overlay.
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
/// else the default inside `bw_stuff`.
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

/// Copies the bundled maps into the game's `maps` tree, new files only.
/// BWAPI opens the `map=` scenario against the game tree's directory, so
/// the maps must exist there too.
fn sync_maps(bundle: &Path, scbw: &Path) -> Result<(), String> {
    let src = bundle.join("maps");
    let dst = scbw.join("maps");
    if !src.is_dir() {
        return Err(format!("bundled maps not found: {}", src.display()));
    }
    let (copied, skipped) = copy_tree(&src, &dst)?;
    println!("maps: {copied} copied, {skipped} already present");
    Ok(())
}

/// Recursively copies new files from `src` into `dst`, reporting the
/// counts of copied and already-present files.
fn copy_tree(src: &Path, dst: &Path) -> Result<(usize, usize), String> {
    fn io_context<T>(result: std::io::Result<T>, path: &Path) -> Result<T, String> {
        result.map_err(|e| format!("{}: {e}", path.display()))
    }
    io_context(fs::create_dir_all(dst), dst)?;
    let mut copied = 0;
    let mut skipped = 0;
    for entry in io_context(fs::read_dir(src), src)? {
        let entry = io_context(entry, src)?;
        let source = entry.path();
        let target = dst.join(entry.file_name());
        let kind = io_context(entry.file_type(), &source)?;
        if kind.is_dir() {
            let (c, s) = copy_tree(&source, &target)?;
            copied += c;
            skipped += s;
        } else if kind.is_file() {
            if target.exists() {
                skipped += 1;
            } else {
                io_context(fs::copy(&source, &target), &source)?;
                println!("map: {} -> {}", source.display(), target.display());
                copied += 1;
            }
        }
    }
    Ok((copied, skipped))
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
