//! Deploys the bot into a StarCraft installation's `bw_data` folder:
//! BWAPI.dll, the polished `bwapi.ini`, `bwheadless.exe`, the maps,
//! and the built bot DLL under `bwapi-data/ai`.

use std::{
    env, fs,
    path::{Path, PathBuf},
    process::{Command, ExitCode},
};

const DEFAULT_SCBW: &str = r"D:\scai\scbw";

/// The cdylib artifact name: the package name with `-` as `_`.
fn bot_dll() -> String {
    format!("{}.dll", env!("CARGO_PKG_NAME").replace('-', "_"))
}

fn main() -> ExitCode {
    if let Err(msg) = run() {
        eprintln!("deploy: {msg}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

fn run() -> Result<(), String> {
    let scbw = scbw_dir()?;
    let dll = find_bot_dll()?;
    let bundle = Path::new(env!("CARGO_MANIFEST_DIR")).join("bw_data");
    if !bundle.is_dir() {
        return Err(format!("bundled bw_data not found: {}", bundle.display()));
    }

    let dest = scbw.join("bw_data");
    let ai_dir = dest.join("bwapi-data").join("ai");
    fs::create_dir_all(&ai_dir).map_err(|e| format!("cannot create {}: {e}", ai_dir.display()))?;

    install_file(&bundle.join("BWAPI.dll"), &dest.join("BWAPI.dll"))?;
    install_file(&bundle.join("bwapi.ini"), &dest.join("bwapi.ini"))?;
    install_if_absent(&bundle.join("bwheadless.exe"), &dest.join("bwheadless.exe"))?;
    sync_maps(&bundle, &dest)?;

    // Deployed under the package name: cargo names the artifact with `_`,
    // the bot is known with `-`.
    let bot = ai_dir.join(format!("{}.dll", env!("CARGO_PKG_NAME")));
    fs::copy(&dll, &bot).map_err(|e| format!("cannot copy {} to {}: {e}", dll.display(), bot.display()))?;
    println!("bot: {} -> {}", dll.display(), bot.display());

    println!();
    run_game(&scbw, &dest)
}

/// Launches the game through bwheadless: from the game root, with the
/// bundled BWAPI.dll. `-e` needs an absolute path: bwheadless does not
/// resolve a relative exe name. The game process runs with the game root
/// as its current directory, so every path inside `bwapi.ini` starts with
/// `bw_data/`; BWAPI itself is pointed at the ini through the
/// `BWAPI_CONFIG_INI` environment variable, otherwise it would read the
/// one in `bwapi-data` beside StarCraft.exe (Config.h: `GetModuleFileNameA
/// (NULL)` + `bwapi-data`). `--headful` keeps the window visible.
fn run_game(scbw: &Path, dest: &Path) -> Result<(), String> {
    let bwheadless = dest.join("bwheadless.exe");
    let status = Command::new(&bwheadless)
        .current_dir(scbw)
        .env("BWAPI_CONFIG_INI", dest.join("bwapi.ini"))
        .args([
            "-e".as_ref(),
            scbw.join("StarCraft.exe").as_os_str(),
            "-l".as_ref(),
            "bw_data/BWAPI.dll".as_ref(),
            "--headful".as_ref(),
        ])
        .status()
        .map_err(|e| format!("cannot run {}: {e}", bwheadless.display()))?;
    if !status.success() {
        return Err(format!("bwheadless exited with {status}"));
    }
    println!("game: exited");
    Ok(())
}

/// The scbw directory: `--scbw <path>`, else `SCBW_DIR`, else the default.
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
    let dir = PathBuf::from(DEFAULT_SCBW);
    if !dir.is_dir() {
        return Err(format!(
            "scbw directory not found: {} (use --scbw or SCBW_DIR)",
            dir.display()
        ));
    }
    Ok(dir)
}

/// Copies a bundled file over the destination one, comparing by checksum.
/// Identical bytes are left alone. A differing destination file is backed
/// up as `<name>.bak` first, and the backup is written once: it keeps the
/// file that was there before the very first deploy, later deploys never
/// overwrite it.
fn install_file(source: &Path, target: &Path) -> Result<(), String> {
    let name = target.file_name().unwrap_or_default().to_string_lossy().into_owned();
    if target.is_file() && !files_differ(source, target)? {
        println!("{name}: already in place");
        return Ok(());
    }
    if target.is_file() {
        // `with_extension` would replace `ini`, the suffix is appended instead.
        let backup = {
            let mut name = target.to_path_buf().into_os_string();
            name.push(".bak");
            PathBuf::from(name)
        };
        if backup.is_file() {
            println!("{name}: backup {} kept", backup.display());
        } else {
            fs::copy(target, &backup)
                .map_err(|e| format!("cannot back up {} to {}: {e}", target.display(), backup.display()))?;
            println!("{name}: previous saved as {}", backup.display());
        }
    }
    fs::copy(source, target).map_err(|e| format!("cannot copy {} to {}: {e}", source.display(), target.display()))?;
    println!("{name}: {} -> {}", source.display(), target.display());
    Ok(())
}

/// Copies a bundled file only when the destination is missing: the file is
/// never replaced, so `install_file` takes its no-backup copy path.
fn install_if_absent(source: &Path, target: &Path) -> Result<(), String> {
    if target.is_file() {
        println!("{}: already in place", target.display());
        return Ok(());
    }
    install_file(source, target)
}

/// Byte comparison stands in for a version check: any difference means a
/// different file worth keeping.
fn files_differ(a: &Path, b: &Path) -> Result<bool, String> {
    let left = fs::read(a).map_err(|e| format!("cannot read {}: {e}", a.display()))?;
    let right = fs::read(b).map_err(|e| format!("cannot read {}: {e}", b.display()))?;
    Ok(left != right)
}

/// The freshly built DLL sits next to this executable in the cargo target dir.
fn find_bot_dll() -> Result<PathBuf, String> {
    let exe = env::current_exe().map_err(|e| format!("cannot locate this executable: {e}"))?;
    let dll = exe.parent().map(Path::to_path_buf).unwrap_or_default().join(bot_dll());
    if !dll.is_file() {
        return Err(format!(
            "bot DLL not found next to the deploy executable: {}\nrun `cargo build` first",
            dll.display()
        ));
    }
    Ok(dll)
}

/// Copies the bundled `maps` tree under `bw_data` without replacing existing files.
fn sync_maps(bundle: &Path, dest: &Path) -> Result<(), String> {
    let src = bundle.join("maps");
    let dst = dest.join("maps");
    if !src.is_dir() {
        return Err(format!("bundled maps not found: {}", src.display()));
    }
    let (copied, skipped) = copy_tree(&src, &dst)?;
    println!("maps: {copied} copied, {skipped} already present");
    Ok(())
}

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
