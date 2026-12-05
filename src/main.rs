//! Deploys the bot into a StarCraft installation's standard layout:
//! `BWAPI.dll` and the bot DLL into `bwapi-data`, the bundled ini options
//! into `bwapi-data/bwapi.ini`, `bwheadless.exe` and the maps into the
//! game root, then launches a match through bwheadless.

use std::{
    env, fs,
    path::{Path, PathBuf},
    process::{Command, ExitCode},
};

/// The scbw tree inside the repo, relative to the crate root.
const DEFAULT_SCBW: &str = "./bw_stuff/scbw";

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
    let bundle = Path::new(env!("CARGO_MANIFEST_DIR")).join("bw_stuff");
    if !bundle.is_dir() {
        return Err(format!("bundled bw_stuff not found: {}", bundle.display()));
    }

    let data = scbw.join("bwapi-data");
    let ai_dir = data.join("ai");
    fs::create_dir_all(&ai_dir).map_err(|e| format!("cannot create {}: {e}", ai_dir.display()))?;

    install_file(&bundle.join("BWAPI.dll"), &data.join("BWAPI.dll"))?;
    write_options(&bundle.join("bwapi.ini"), &data.join("bwapi.ini"))?;
    install_if_absent(&bundle.join("bwheadless.exe"), &scbw.join("bwheadless.exe"))?;
    sync_maps(&bundle, &scbw)?;

    // Deployed under the package name: cargo names the artifact with `_`,
    // the bot is known with `-`.
    let bot = ai_dir.join(format!("{}.dll", env!("CARGO_PKG_NAME")));
    fs::copy(&dll, &bot).map_err(|e| format!("cannot copy {} to {}: {e}", dll.display(), bot.display()))?;
    println!("bot: {} -> {}", dll.display(), bot.display());

    println!();
    run_game(&scbw)
}

/// Launches the game through bwheadless: from the game root, loading the
/// BWAPI.dll beside StarCraft.exe's `bwapi-data`. `-e` needs an absolute
/// path: bwheadless does not resolve a relative exe name. The game process
/// runs with the game root as its current directory, so `ai=`, `map=` and
/// `save_replay` in `bwapi.ini` are relative to it. `--headful` keeps the
/// window visible for the bot overlay.
fn run_game(scbw: &Path) -> Result<(), String> {
    let bwheadless = scbw.join("bwheadless.exe");
    let status = Command::new(&bwheadless)
        .current_dir(scbw)
        .arg("-e")
        .arg(scbw.join("StarCraft.exe"))
        .arg("-l")
        .arg("bwapi-data/BWAPI.dll")
        .arg("--headful")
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
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join(DEFAULT_SCBW);
    if !dir.is_dir() {
        return Err(format!(
            "scbw directory not found: {} (use --scbw or SCBW_DIR)",
            dir.display()
        ));
    }
    Ok(dir)
}

/// Copies a bundled file over the destination one, comparing bytes.
/// Identical files are left alone. A differing destination file is backed
/// up as `<name>.bak` first, and the backup is written once: it keeps the
/// file that was there before the very first deploy, later deploys never
/// overwrite it.
fn install_file(source: &Path, target: &Path) -> Result<(), String> {
    let name = target.file_name().unwrap_or_default().to_string_lossy().into_owned();
    if target.is_file() {
        if !files_differ(source, target)? {
            println!("{name}: already in place");
            return Ok(());
        }
        backup_once(target)?;
    }
    fs::copy(source, target).map_err(|e| format!("cannot copy {} to {}: {e}", source.display(), target.display()))?;
    println!("{name}: {} -> {}", source.display(), target.display());
    Ok(())
}

/// Copies a bundled file only when the destination is missing: an absent
/// target skips both the comparison and the backup in `install_file`.
fn install_if_absent(source: &Path, target: &Path) -> Result<(), String> {
    if target.is_file() {
        println!("{}: already in place", target.display());
        return Ok(());
    }
    install_file(source, target)
}

/// Saves `file` as `file.bak` if no backup exists yet.
fn backup_once(file: &Path) -> Result<(), String> {
    let name = file.file_name().unwrap_or_default().to_string_lossy().into_owned();
    // `with_extension` would replace `ini`, the suffix is appended instead.
    let backup = {
        let mut path = file.to_path_buf().into_os_string();
        path.push(".bak");
        PathBuf::from(path)
    };
    if backup.is_file() {
        println!("{name}: backup {} kept", backup.display());
    } else {
        fs::copy(file, &backup)
            .map_err(|e| format!("cannot back up {} to {}: {e}", file.display(), backup.display()))?;
        println!("{name}: previous saved as {}", backup.display());
    }
    Ok(())
}

/// Byte comparison stands in for a version check: any difference means a
/// different file worth keeping.
fn files_differ(a: &Path, b: &Path) -> Result<bool, String> {
    let left = fs::read(a).map_err(|e| format!("cannot read {}: {e}", a.display()))?;
    let right = fs::read(b).map_err(|e| format!("cannot read {}: {e}", b.display()))?;
    Ok(left != right)
}

/// Applies the bundled ini options to the game's ini: reads both files,
/// merges, and on change backs the target up once and writes it.
fn write_options(source: &Path, target: &Path) -> Result<(), String> {
    let source_text = fs::read_to_string(source).map_err(|e| format!("cannot read {}: {e}", source.display()))?;
    let text = fs::read_to_string(target).map_err(|e| format!("cannot read {}: {e}", target.display()))?;
    let Some(merged) = merge_options(&text, &parse_options(&source_text)) else {
        println!("bwapi.ini: already up to date");
        return Ok(());
    };
    backup_once(target)?;
    fs::write(target, merged).map_err(|e| format!("cannot write {}: {e}", target.display()))?;
    Ok(())
}

/// Merges the options into the ini text: a key present as an active line
/// under its section gets its value replaced, a missing key is appended
/// after its section header (a missing section is appended whole). Line
/// endings are kept, everything the options do not set is untouched.
/// `None` when the text already matches.
fn merge_options(text: &str, options: &[IniOption]) -> Option<String> {
    let eol = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let mut lines: Vec<String> = text.split_inclusive('\n').map(String::from).collect();
    let mut applied = vec![false; options.len()];
    let mut changed = false;
    let mut section = String::new();
    for line in &mut lines {
        let trimmed = line.trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            section = trimmed[1..trimmed.len() - 1].to_string();
            continue;
        }
        let Some(eq) = trimmed.find('=') else {
            continue;
        };
        let content_len = line.trim_end_matches(['\r', '\n']).len();
        let key = trimmed[..eq].trim();
        let value = trimmed[eq + 1..].trim();
        for (i, (opt_section, opt_key, opt_value)) in options.iter().enumerate() {
            if !applied[i] && *opt_section == section && opt_key == key {
                applied[i] = true;
                if value != *opt_value {
                    *line = format!("{key}={opt_value}{}", &line[content_len..]);
                    changed = true;
                }
                break;
            }
        }
    }

    // The keys that found no active line: after the section header, or a
    // fresh section at the end.
    for (i, (opt_section, opt_key, opt_value)) in options.iter().enumerate() {
        if applied[i] {
            continue;
        }
        let header = format!("[{opt_section}]");
        match lines.iter().position(|line| line.trim() == header) {
            Some(pos) => lines.insert(pos + 1, format!("{opt_key}={opt_value}{eol}")),
            None => {
                lines.push(String::from(eol));
                lines.push(format!("{header}{eol}"));
                lines.push(format!("{opt_key}={opt_value}{eol}"));
            }
        }
        changed = true;
    }

    changed.then(|| lines.concat())
}

/// One `section`, `key` and `value` of an active `key=value` line.
type IniOption = (String, String, String);

/// The options of every active `key=value` line.
fn parse_options(text: &str) -> Vec<IniOption> {
    let mut options = Vec::new();
    let mut section = String::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with(';') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            section = line[1..line.len() - 1].to_string();
            continue;
        }
        if let Some(eq) = line.find('=') {
            options.push((
                section.clone(),
                line[..eq].trim().to_string(),
                line[eq + 1..].trim().to_string(),
            ));
        }
    }
    options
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

/// Copies the bundled `maps` tree into the game root without replacing
/// existing files.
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

#[cfg(test)]
mod tests {
    use super::*;

    const TEMPLATE: &str = "; comment\r\n[ai]\r\n;ai=bwapi-data/AI/ExampleAIModule.dll\r\n[auto_menu]\r\nauto_menu=SINGLE_PLAYER\r\nmap=maps/old.scx\r\nrace=Terran\r\n[window]\r\nwidth=1024\r\nheight=768\r\n[starcraft]\r\nspeed_override=0\r\nseed_override=42\r\n";
    const OPTIONS: &str = "[ai]\r\nai=bwapi-data/ai/reactor-bot.dll\r\n\r\n[auto_menu]\r\nmap=maps/sscai/(4)Andromeda.scx\r\nrace=Zerg\r\n\r\n[window]\r\nwidth=640\r\n\r\n[starcraft]\r\nspeed_override=1\r\n";

    /// The merge keeps what the bundle does not set: the commented ai
    /// template line, other keys, comments and line endings. The appended
    /// `ai` key lands right under its section header. A second merge of
    /// the merged text changes nothing.
    #[test]
    fn merge_options_merges_into_template() {
        let options = parse_options(OPTIONS);
        let merged = merge_options(TEMPLATE, &options).expect("the template differs from the options");
        for line in [
            "; comment",
            ";ai=bwapi-data/AI/ExampleAIModule.dll",
            "ai=bwapi-data/ai/reactor-bot.dll",
            "auto_menu=SINGLE_PLAYER",
            "map=maps/sscai/(4)Andromeda.scx",
            "race=Zerg",
            "width=640",
            "height=768",
            "speed_override=1",
            "seed_override=42",
        ] {
            assert!(merged.lines().any(|l| l == line), "missing: {line}");
        }
        assert!(merged.contains("\r\n"), "line endings must be kept");
    }

    /// Matching text merges to nothing.
    #[test]
    fn merge_options_of_equal_text_is_none() {
        let options = parse_options(OPTIONS);
        let merged = merge_options(TEMPLATE, &options).expect("the template differs from the options");
        assert!(merge_options(&merged, &options).is_none());
    }
}
