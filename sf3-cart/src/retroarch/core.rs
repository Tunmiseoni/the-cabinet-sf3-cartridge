use std::path::{Path, PathBuf};

#[cfg(target_os = "macos")]
pub(super) const DEFAULT_PROGRAM: &str = "/Applications/RetroArch.app/Contents/MacOS/RetroArch";
#[cfg(target_os = "linux")]
pub(super) const DEFAULT_PROGRAM: &str = "retroarch";
#[cfg(target_os = "windows")]
pub(super) const DEFAULT_PROGRAM: &str = "retroarch.exe";

pub(crate) const fn core_file_name() -> &'static str {
    #[cfg(target_os = "macos")]
    {
        "fbneo_libretro.dylib"
    }
    #[cfg(target_os = "linux")]
    {
        "fbneo_libretro.so"
    }
    #[cfg(target_os = "windows")]
    {
        "fbneo_libretro.dll"
    }
}

/// RetroArch resolves a loaded core's capability metadata by matching
/// `path_basename_nocompression(core_path)` against its own scanned core list (`core_info_find_internal`
/// in `core_info.c`). A miss leaves a zeroed entry, so `core_info_current_supports_netplay()` reports
/// no netplay support even for a perfectly good core. Placing this `.info` beside a core in a scanned
/// directory makes the lookup hit and declares deterministic savestates. See docs/10-lobby-spike.md (L9).
pub(super) fn core_info_file_name() -> String {
    let stem = core_file_name()
        .rsplit_once('.')
        .map_or(core_file_name(), |(stem, _)| stem);
    format!("{stem}.info")
}

pub(super) const CORE_INFO_BODY: &str = "\
display_name = \"FinalBurn Neo\"
corename = \"FBNeo\"
categories = \"Emulator\"
authors = \"FBNeo team\"
license = \"Non-commercial\"
savestate = \"true\"
savestate_features = \"deterministic\"
";

fn standard_core_dirs(home: Option<&Path>) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = Vec::new();

    #[cfg(target_os = "macos")]
    {
        if let Some(home) = home {
            dirs.push(home.join("Library/Application Support/RetroArch/cores"));
        }
    }

    #[cfg(target_os = "linux")]
    {
        if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME") {
            dirs.push(PathBuf::from(xdg).join("retroarch/cores"));
        }
        if let Some(home) = home {
            dirs.push(home.join(".config/retroarch/cores"));
            dirs.push(home.join(".var/app/org.libretro.RetroArch/config/retroarch/cores"));
        }
    }

    #[cfg(target_os = "windows")]
    {
        let _ = home;
        dirs.push(PathBuf::from("C:/RetroArch-Win64/cores"));
        dirs.push(PathBuf::from("C:/RetroArch/cores"));
        if let Some(appdata) = std::env::var_os("APPDATA") {
            dirs.push(PathBuf::from(appdata).join("RetroArch/cores"));
        }
    }

    dirs
}

fn autoconfig_dirs(program: &Path, home: Option<&Path>) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = Vec::new();

    #[cfg(target_os = "macos")]
    {
        if let Some(home) = home {
            dirs.push(home.join("Library/Application Support/RetroArch/autoconfig"));
        }
    }

    #[cfg(target_os = "linux")]
    {
        if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME") {
            dirs.push(PathBuf::from(xdg).join("retroarch/autoconfig"));
        }
        if let Some(home) = home {
            dirs.push(home.join(".config/retroarch/autoconfig"));
            dirs.push(home.join(".var/app/org.libretro.RetroArch/config/retroarch/autoconfig"));
        }
    }

    #[cfg(target_os = "windows")]
    {
        let _ = home;
        dirs.push(PathBuf::from("C:/RetroArch-Win64/autoconfig"));
        dirs.push(PathBuf::from("C:/RetroArch/autoconfig"));
        if let Some(appdata) = std::env::var_os("APPDATA") {
            dirs.push(PathBuf::from(appdata).join("RetroArch/autoconfig"));
        }
    }

    if let Some(parent) = program
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        dirs.push(parent.join("autoconfig"));
    }

    dirs
}

pub(super) fn resolve_autoconfig_dir(program: &Path, home: Option<&Path>) -> Option<PathBuf> {
    autoconfig_dirs(program, home)
        .into_iter()
        .find(|dir| dir.is_dir())
}

/// Locate the host's real `retroarch.cfg` (read-only) from the same roots as the
/// autoconfig search. Recent RetroArch stores it under `<root>/config/`; older installs
/// keep it at `<root>/`.
pub(super) fn resolve_host_config(program: &Path, home: Option<&Path>) -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    for dir in autoconfig_dirs(program, home) {
        if let Some(root) = dir.parent() {
            candidates.push(root.join("retroarch.cfg"));
            candidates.push(root.join("config").join("retroarch.cfg"));
        }
    }
    candidates.into_iter().find(|path| path.is_file())
}

/// Read a `key = "value"` line from a RetroArch config, ignoring comments and blank lines.
fn config_value(contents: &str, key: &str) -> Option<String> {
    for line in contents.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((name, value)) = line.split_once('=') else {
            continue;
        };
        if name.trim() != key {
            continue;
        }
        let value = value.trim();
        let value = value
            .strip_prefix('"')
            .and_then(|value| value.strip_suffix('"'))
            .unwrap_or(value);
        return Some(value.to_string());
    }
    None
}

fn expand_tilde(value: &str, home: Option<&Path>) -> Option<PathBuf> {
    let value = value.trim();
    if value.is_empty() {
        return None;
    }
    if value == "~" {
        return home.map(Path::to_path_buf);
    }
    if let Some(rest) = value.strip_prefix("~/") {
        return home.map(|home| home.join(rest));
    }
    Some(PathBuf::from(value))
}

/// The host's `system_directory` setting (tilde-expanded), so a session can seed its own
/// system dir from the player's existing BIOS/samples before repointing it.
pub(super) fn resolve_host_system_dir(
    host_config: Option<&Path>,
    home: Option<&Path>,
) -> Option<PathBuf> {
    let contents = std::fs::read_to_string(host_config?).ok()?;
    expand_tilde(&config_value(&contents, "system_directory")?, home)
}
/// The host's "Config" directory setting (`rgui_config_directory`), where RetroArch keeps per-core
/// option files as `<dir>/<core_name>/<core_name>.opt`. Empty until the host sets it.
fn configured_config_dir(host_config: Option<&Path>, home: Option<&Path>) -> Option<PathBuf> {
    let contents = std::fs::read_to_string(host_config?).ok()?;
    expand_tilde(&config_value(&contents, "rgui_config_directory")?, home)
}

/// The directories whose per-core subdirectories hold RetroArch's option files
/// (`<base>/<core>/<core>.opt`), most authoritative first.
///
/// RetroArch resolves the base as `rgui_config_directory`, else the directory of the config it
/// loaded, else the platform default (`<retroarch root>/config`: `application_data/config` on
/// macOS, `base_path/config` on Linux, `:\config` — the executable's directory — on Windows).
fn core_options_bases(
    program: &Path,
    host_config: Option<&Path>,
    home: Option<&Path>,
) -> Vec<PathBuf> {
    let mut bases: Vec<PathBuf> = Vec::new();
    let mut push = |base: PathBuf| {
        if !bases.contains(&base) {
            bases.push(base);
        }
    };

    if let Some(dir) = configured_config_dir(host_config, home) {
        push(dir);
    }
    if let Some(dir) = host_config.and_then(Path::parent) {
        push(dir.to_path_buf());
    }
    for dir in autoconfig_dirs(program, home) {
        if let Some(root) = dir.parent() {
            push(root.join("config"));
        }
    }
    bases
}

/// Whether a file looks like a core-options file for the FBNeo core, so a sibling core's `.opt`
/// is never mistaken for it.
fn has_fbneo_options(path: &Path) -> bool {
    let Ok(raw) = std::fs::read_to_string(path) else {
        return false;
    };
    raw.lines().any(|line| {
        let line = line.trim();
        !line.is_empty()
            && !line.starts_with('#')
            && line
                .split_once('=')
                .is_some_and(|(name, _)| name.trim().starts_with("fbneo-"))
    })
}

/// Pick the option file RetroArch would load from a per-core options directory: the game-specific
/// one (when the host has game-specific options on), else the per-core file, else the most
/// recently written `.opt` (a folder-specific file).
fn pick_core_options_file(
    core_dir: &Path,
    rom_path: &Path,
    game_specific: bool,
) -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = std::fs::read_dir(core_dir)
        .ok()?
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.extension()
                .and_then(|value| value.to_str())
                .is_some_and(|value| value.eq_ignore_ascii_case("opt"))
        })
        .filter(|path| has_fbneo_options(path))
        .collect();
    if candidates.is_empty() {
        return None;
    }

    let matches_stem = |path: &PathBuf, stem: &str| {
        path.file_stem()
            .and_then(|value| value.to_str())
            .is_some_and(|value| value == stem)
    };
    if game_specific {
        if let Some(stem) = rom_path.file_stem().and_then(|value| value.to_str()) {
            if let Some(found) = candidates.iter().find(|path| matches_stem(path, stem)) {
                return Some(found.clone());
            }
        }
    }
    if let Some(name) = core_dir.file_name().and_then(|value| value.to_str()) {
        if let Some(found) = candidates.iter().find(|path| matches_stem(path, name)) {
            return Some(found.clone());
        }
    }

    candidates.sort_by_key(|path| {
        std::fs::metadata(path)
            .and_then(|meta| meta.modified())
            .ok()
    });
    candidates.pop()
}

/// The host's global core-options file: the configured `core_options_path`, else
/// `retroarch-core-options.cfg` beside the config file (RetroArch's own fallback).
fn global_core_options_path(
    host_config: Option<&Path>,
    configured: Option<&str>,
    home: Option<&Path>,
) -> Option<PathBuf> {
    let path = configured
        .and_then(|value| expand_tilde(value, home))
        .or_else(|| {
            host_config
                .and_then(Path::parent)
                .map(|dir| dir.join("retroarch-core-options.cfg"))
        })?;
    path.is_file().then_some(path)
}

/// Locate the core-options file a launch would otherwise read, so a Cabinet session can carry the
/// player's own FBNeo options with our preset on top. Mirrors RetroArch's resolution
/// (`runloop_init_core_options_path`): a game-specific `.opt` when `game_specific_options` is on,
/// else the per-core `.opt`, else the global `core_options_path`.
pub(super) fn resolve_core_options_source(
    program: &Path,
    host_config: Option<&Path>,
    rom_path: &Path,
    home: Option<&Path>,
) -> Option<PathBuf> {
    resolve_core_options_source_in(
        &core_options_bases(program, host_config, home),
        host_config,
        rom_path,
        home,
    )
}

/// The resolution itself, against an explicit list of option directories, so tests do not depend on
/// the standard paths of the machine running them (`autoconfig_dirs` reads `XDG_CONFIG_HOME`,
/// `%APPDATA%`, and the like).
fn resolve_core_options_source_in(
    bases: &[PathBuf],
    host_config: Option<&Path>,
    rom_path: &Path,
    home: Option<&Path>,
) -> Option<PathBuf> {
    let host = host_config.and_then(|path| std::fs::read_to_string(path).ok());
    let value = |key: &str| host.as_deref().and_then(|raw| config_value(raw, key));

    let configured = value("core_options_path");
    if value("global_core_options").as_deref() == Some("true") {
        return global_core_options_path(host_config, configured.as_deref(), home);
    }

    let game_specific = value("game_specific_options").as_deref() == Some("true");
    for base in bases {
        let Ok(entries) = std::fs::read_dir(base) else {
            continue;
        };
        let mut core_dirs: Vec<PathBuf> = entries
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| path.is_dir())
            .collect();
        core_dirs.sort();
        for core_dir in core_dirs {
            if let Some(found) = pick_core_options_file(&core_dir, rom_path, game_specific) {
                return Some(found);
            }
        }
    }

    global_core_options_path(host_config, configured.as_deref(), home)
}

/// The directories RetroArch may scan for cores, most authoritative first: the host config's
/// `libretro_directory`, then the program-relative `cores/`, then the per-OS standard paths.
pub(super) fn retroarch_core_dirs(
    host_config: Option<&Path>,
    program: &Path,
    home: Option<&Path>,
) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = Vec::new();
    let push = |dirs: &mut Vec<PathBuf>, dir: PathBuf| {
        if !dirs.contains(&dir) {
            dirs.push(dir);
        }
    };

    if let Some(config) = host_config {
        if let Ok(contents) = std::fs::read_to_string(config) {
            if let Some(value) = config_value(&contents, "libretro_directory") {
                if let Some(dir) = expand_tilde(&value, home) {
                    push(&mut dirs, dir);
                }
            }
        }
    }
    if let Some(parent) = program
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        push(&mut dirs, parent.join("cores"));
    }
    for dir in standard_core_dirs(home) {
        push(&mut dirs, dir);
    }
    dirs
}

/// The directory to install the core into: the first candidate that already exists, else the first
/// non-program standard path (so a fresh install lands where RetroArch scans by default).
pub(super) fn resolve_retroarch_core_dir(
    host_config: Option<&Path>,
    program: &Path,
    home: Option<&Path>,
) -> Option<PathBuf> {
    let dirs = retroarch_core_dirs(host_config, program, home);
    if let Some(existing) = dirs.iter().find(|dir| dir.is_dir()) {
        return Some(existing.clone());
    }
    standard_core_dirs(home).into_iter().next()
}

/// Guarantee a core named exactly `fbneo_libretro.<ext>` exists in `core_dir`, so RetroArch's
/// basename lookup hits, with a deterministic `.info` beside it. Existing files are left
/// untouched; otherwise the core we are about to load (`source`) is copied in. Returns the files
/// it created, so the session can remove them again when it ends.
pub(crate) fn ensure_core_visible(
    source: &Path,
    core_dir: &Path,
) -> crate::util::Result<Vec<PathBuf>> {
    let dest = core_dir.join(core_file_name());
    if dest.is_file() {
        return Ok(Vec::new());
    }
    std::fs::create_dir_all(core_dir)
        .map_err(|err| format!("cannot create {}: {err}", core_dir.display()))?;
    std::fs::copy(source, &dest).map_err(|err| {
        format!(
            "cannot place the FBNeo core in {} ({err}) — check permissions, or install FBNeo through RetroArch's core downloader",
            core_dir.display()
        )
    })?;
    let mut created = vec![dest];
    let info = core_dir.join(core_info_file_name());
    if !info.exists() {
        std::fs::write(&info, CORE_INFO_BODY)
            .map_err(|err| format!("cannot write {}: {err}", info.display()))?;
        created.push(info);
    }
    log::info!(
        "placed the FBNeo core in {} so RetroArch can resolve its netplay support",
        core_dir.display()
    );
    Ok(created)
}

#[cfg(test)]
mod tests {
    use crate::retroarch::test_support::Scratch;
    use std::path::{Path, PathBuf};

    use super::*;

    #[test]
    fn autoconfig_candidates_include_the_host_standard_dir() {
        let home = Path::new("/home/player");
        let dirs = autoconfig_dirs(Path::new("retroarch"), Some(home));
        #[cfg(target_os = "macos")]
        assert!(dirs.contains(&home.join("Library/Application Support/RetroArch/autoconfig")));
        #[cfg(target_os = "linux")]
        assert!(dirs.contains(&home.join(".config/retroarch/autoconfig")));
        #[cfg(target_os = "windows")]
        assert!(dirs
            .iter()
            .any(|path| path.to_string_lossy().contains("RetroArch-Win64")));
    }

    #[test]
    fn resolve_autoconfig_dir_prefers_the_first_existing_directory() {
        let scratch = Scratch::new("autoconfig");
        let program = scratch.dir.join("RetroArch.app/Contents/MacOS/retroarch");
        let program_autoconfig = program.parent().unwrap().join("autoconfig");
        std::fs::create_dir_all(&program_autoconfig).unwrap();
        let home = scratch.dir.join("home");
        std::fs::create_dir_all(&home).unwrap();
        assert_eq!(
            resolve_autoconfig_dir(&program, Some(&home)),
            Some(program_autoconfig)
        );
    }

    #[test]
    fn resolve_autoconfig_dir_is_none_when_nothing_exists() {
        let scratch = Scratch::new("no-autoconfig");
        let program = scratch.dir.join("bin/retroarch");
        let home = scratch.dir.join("home");
        std::fs::create_dir_all(&home).unwrap();
        assert!(resolve_autoconfig_dir(&program, Some(&home)).is_none());
    }

    #[test]
    fn resolve_host_config_finds_the_config_under_the_config_dir() {
        let scratch = Scratch::new("host-config");
        let program = scratch.dir.join("bin/retroarch");
        let bin = program.parent().unwrap();
        std::fs::create_dir_all(bin.join("autoconfig")).unwrap();
        std::fs::create_dir_all(bin.join("config")).unwrap();
        let cfg = bin.join("config/retroarch.cfg");
        std::fs::write(&cfg, "input_cheat_toggle = \"u\"\n").unwrap();
        let home = scratch.dir.join("home");
        std::fs::create_dir_all(&home).unwrap();
        assert_eq!(resolve_host_config(&program, Some(&home)), Some(cfg));
    }

    #[test]
    fn resolve_host_config_prefers_a_root_level_config() {
        let scratch = Scratch::new("host-config-root");
        let program = scratch.dir.join("bin/retroarch");
        let bin = program.parent().unwrap();
        std::fs::create_dir_all(bin.join("config")).unwrap();
        let root_cfg = bin.join("retroarch.cfg");
        std::fs::write(&root_cfg, "").unwrap();
        std::fs::write(bin.join("config/retroarch.cfg"), "").unwrap();
        let home = scratch.dir.join("home");
        std::fs::create_dir_all(&home).unwrap();
        assert_eq!(resolve_host_config(&program, Some(&home)), Some(root_cfg));
    }

    #[test]
    fn resolve_host_config_is_none_when_absent() {
        let scratch = Scratch::new("host-config-missing");
        let program = scratch.dir.join("bin/retroarch");
        let home = scratch.dir.join("home");
        std::fs::create_dir_all(&home).unwrap();
        assert!(resolve_host_config(&program, Some(&home)).is_none());
    }

    #[test]
    fn core_info_file_name_replaces_the_extension_with_info() {
        assert_eq!(core_info_file_name(), "fbneo_libretro.info");
    }

    #[test]
    fn resolve_host_system_dir_expands_the_configured_value() {
        let scratch = Scratch::new("host-system-dir");
        let host_config = scratch.dir.join("retroarch.cfg");
        std::fs::write(&host_config, "system_directory = \"~/retro-system\"\n").unwrap();
        assert_eq!(
            resolve_host_system_dir(Some(&host_config), Some(Path::new("/home/player"))),
            Some(PathBuf::from("/home/player/retro-system"))
        );
        assert_eq!(resolve_host_system_dir(Some(&host_config), None), None);
        let unset = scratch.dir.join("no-system.cfg");
        std::fs::write(&unset, "video_driver = \"vulkan\"\n").unwrap();
        assert_eq!(resolve_host_system_dir(Some(&unset), None), None);
        assert_eq!(resolve_host_system_dir(None, None), None);
    }

    #[test]
    fn config_value_reads_a_quoted_setting() {
        let contents = "# comment\nfoo = \"bar\"\nlibretro_directory = \"/cores/here\"\n";
        assert_eq!(
            config_value(contents, "libretro_directory").as_deref(),
            Some("/cores/here")
        );
        assert_eq!(config_value(contents, "missing"), None);
        assert_eq!(config_value("x = y", "x").as_deref(), Some("y"));
    }

    #[test]
    fn expand_tilde_uses_the_home_dir() {
        let home = Path::new("/home/player");
        assert_eq!(
            expand_tilde("~/r", Some(home)),
            Some(PathBuf::from("/home/player/r"))
        );
        assert_eq!(
            expand_tilde("~", Some(home)),
            Some(PathBuf::from("/home/player"))
        );
        assert_eq!(
            expand_tilde("/abs", Some(home)),
            Some(PathBuf::from("/abs"))
        );
        assert_eq!(expand_tilde("  ", Some(home)), None);
    }

    #[test]
    fn retroarch_core_dirs_prefers_the_configured_directory() {
        let scratch = Scratch::new("core-dirs");
        let config = scratch.dir.join("retroarch.cfg");
        std::fs::write(&config, "libretro_directory = \"~/retroarch-cores\"\n").unwrap();
        let home = Path::new("/home/player");
        let dirs = retroarch_core_dirs(Some(&config), Path::new("/opt/retroarch"), Some(home));
        assert_eq!(dirs.first(), Some(&home.join("retroarch-cores")));
    }

    #[test]
    fn resolve_retroarch_core_dir_prefers_the_existing_directory() {
        let scratch = Scratch::new("core-dir-existing");
        let configured = scratch.dir.join("configured-cores");
        std::fs::create_dir_all(&configured).unwrap();
        let config = scratch.dir.join("retroarch.cfg");
        std::fs::write(
            &config,
            format!("libretro_directory = \"{}\"\n", configured.display()),
        )
        .unwrap();
        assert_eq!(
            resolve_retroarch_core_dir(Some(&config), Path::new("/opt/retroarch"), None),
            Some(configured)
        );
    }

    #[test]
    fn ensure_core_visible_installs_a_missing_core_and_info() {
        let scratch = Scratch::new("ensure-core");
        let source = scratch.dir.join("source-core");
        std::fs::write(&source, b"core-bytes").unwrap();
        let core_dir = scratch.dir.join("retroarch/cores");

        assert_eq!(ensure_core_visible(&source, &core_dir).unwrap().len(), 2);
        assert_eq!(
            std::fs::read(core_dir.join(core_file_name())).unwrap(),
            b"core-bytes"
        );
        let contents = std::fs::read_to_string(core_dir.join(core_info_file_name())).unwrap();
        assert!(contents.contains("savestate = \"true\""));
        assert!(contents.contains("savestate_features = \"deterministic\""));
        assert!(contents.contains("corename = \"FBNeo\""));
    }

    #[test]
    fn ensure_core_visible_leaves_an_existing_core_untouched() {
        let scratch = Scratch::new("ensure-core-existing");
        let source = scratch.dir.join("source-core");
        std::fs::write(&source, b"ours").unwrap();
        let core_dir = scratch.dir.join("retroarch/cores");
        std::fs::create_dir_all(&core_dir).unwrap();
        let existing = core_dir.join(core_file_name());
        std::fs::write(&existing, b"theirs").unwrap();

        assert!(ensure_core_visible(&source, &core_dir).unwrap().is_empty());
        assert_eq!(std::fs::read(&existing).unwrap(), b"theirs");
        assert!(!core_dir.join(core_info_file_name()).exists());
    }

    #[test]
    fn ensure_core_visible_reports_a_copy_failure() {
        let scratch = Scratch::new("ensure-core-fail");
        let error = ensure_core_visible(
            &scratch.dir.join("absent-core"),
            &scratch.dir.join("retroarch/cores"),
        )
        .unwrap_err();
        assert!(error.to_string().contains("FBNeo core"));
    }

    #[test]
    fn has_fbneo_options_recognizes_only_fbneo_files() {
        let scratch = Scratch::new("fbneo-options-detect");
        let fbneo = scratch.dir.join("FBNeo.opt");
        std::fs::write(&fbneo, "fbneo-socd = \"3\"\n").unwrap();
        let snes = scratch.dir.join("snes9x.opt");
        std::fs::write(&snes, "snes9x_region = \"auto\"\n").unwrap();
        assert!(has_fbneo_options(&fbneo));
        assert!(!has_fbneo_options(&snes));
        assert!(!has_fbneo_options(&scratch.dir.join("missing.opt")));
    }

    #[test]
    fn core_options_bases_end_with_the_program_config_directory() {
        let program = Path::new("/opt/RetroArch/retroarch");
        let bases = core_options_bases(program, None, None);
        assert_eq!(bases.last(), Some(&PathBuf::from("/opt/RetroArch/config")));
    }

    #[test]
    fn core_options_bases_prefer_the_configured_config_directory() {
        let scratch = Scratch::new("bases-configured");
        let custom = scratch.dir.join("my-config");
        let host_config = scratch.dir.join("retroarch.cfg");
        std::fs::write(
            &host_config,
            format!("rgui_config_directory = \"{}\"\n", custom.display()),
        )
        .unwrap();
        let bases = core_options_bases(
            Path::new("/opt/RetroArch/retroarch"),
            Some(&host_config),
            None,
        );
        assert_eq!(bases.first(), Some(&custom));
    }

    #[test]
    fn configured_config_dir_expands_a_home_relative_value() {
        let scratch = Scratch::new("config-dir-tilde");
        let host_config = scratch.dir.join("retroarch.cfg");
        std::fs::write(&host_config, "rgui_config_directory = \"~/retro-cfg\"\n").unwrap();
        assert_eq!(
            configured_config_dir(Some(&host_config), Some(Path::new("/home/player"))),
            Some(PathBuf::from("/home/player/retro-cfg"))
        );
        assert_eq!(configured_config_dir(Some(&host_config), None), None);
    }

    #[test]
    fn configured_config_dir_is_none_without_the_setting() {
        let scratch = Scratch::new("config-dir-unset");
        let host_config = scratch.dir.join("retroarch.cfg");
        std::fs::write(&host_config, "video_driver = \"vulkan\"\n").unwrap();
        assert_eq!(configured_config_dir(Some(&host_config), None), None);
    }

    #[test]
    #[ignore = "reads the live RetroArch config to check the core-options lookup"]
    fn live_resolves_the_host_core_options() {
        let program = Path::new(DEFAULT_PROGRAM);
        let home = crate::util::home_dir();
        let Some(host_config) = resolve_host_config(program, home.as_deref()) else {
            eprintln!("skipping: no RetroArch config found");
            return;
        };
        let resolved = resolve_core_options_source(
            program,
            Some(&host_config),
            Path::new("/tmp/sfiii3nr1.zip"),
            home.as_deref(),
        );
        println!("host config: {}", host_config.display());
        match resolved {
            Some(path) => {
                assert!(path.is_file(), "{} is missing", path.display());
                assert!(
                    has_fbneo_options(&path),
                    "{} carries no fbneo- options",
                    path.display()
                );
                println!("core options: {}", path.display());
            }
            None => eprintln!("no FBNeo core options file found (nothing to preserve)"),
        }
    }

    #[test]
    fn resolve_core_options_source_finds_options_in_the_configured_config_dir() {
        let scratch = Scratch::new("source-configured");
        let custom = scratch.dir.join("my-config");
        std::fs::create_dir_all(custom.join("FinalBurn Neo")).unwrap();
        let per_core = custom.join("FinalBurn Neo/FinalBurn Neo.opt");
        std::fs::write(&per_core, "fbneo-socd = \"3\"\n").unwrap();
        let host_config = scratch.dir.join("retroarch.cfg");
        std::fs::write(
            &host_config,
            format!(
                "rgui_config_directory = \"{}\"\ngame_specific_options = \"true\"\n",
                custom.display()
            ),
        )
        .unwrap();

        let resolved = resolve_core_options_source(
            Path::new("/opt/RetroArch/retroarch"),
            Some(&host_config),
            &scratch.dir.join("sfiii3nr1.zip"),
            None,
        );
        assert_eq!(resolved, Some(per_core));
    }

    #[test]
    fn pick_core_options_file_prefers_the_per_core_file() {
        let scratch = Scratch::new("pick-per-core");
        let core_dir = scratch.dir.join("FinalBurn Neo");
        std::fs::create_dir_all(&core_dir).unwrap();
        std::fs::write(core_dir.join("FinalBurn Neo.opt"), "fbneo-socd = \"3\"\n").unwrap();
        std::fs::write(core_dir.join("roms.opt"), "fbneo-hiscores = \"enabled\"\n").unwrap();
        std::fs::write(core_dir.join("snes9x.opt"), "snes9x_region = \"auto\"\n").unwrap();
        let picked = pick_core_options_file(&core_dir, &scratch.dir.join("sfiii3nr1.zip"), true);
        assert_eq!(picked, Some(core_dir.join("FinalBurn Neo.opt")));
    }

    #[test]
    fn pick_core_options_file_prefers_the_game_specific_file_when_enabled() {
        let scratch = Scratch::new("pick-game");
        let core_dir = scratch.dir.join("FinalBurn Neo");
        std::fs::create_dir_all(&core_dir).unwrap();
        let per_core = core_dir.join("FinalBurn Neo.opt");
        std::fs::write(&per_core, "fbneo-socd = \"3\"\n").unwrap();
        let game = core_dir.join("sfiii3nr1.opt");
        std::fs::write(&game, "fbneo-socd = \"0\"\n").unwrap();
        let rom = scratch.dir.join("sfiii3nr1.zip");
        assert_eq!(pick_core_options_file(&core_dir, &rom, true), Some(game));
        assert_eq!(
            pick_core_options_file(&core_dir, &rom, false),
            Some(per_core)
        );
    }

    #[test]
    fn pick_core_options_file_is_none_without_fbneo_options() {
        let scratch = Scratch::new("pick-empty");
        let core_dir = scratch.dir.join("Some Core");
        std::fs::create_dir_all(&core_dir).unwrap();
        std::fs::write(core_dir.join("Some Core.opt"), "other = \"1\"\n").unwrap();
        assert!(pick_core_options_file(&core_dir, &scratch.dir.join("rom.zip"), true).is_none());
    }

    #[test]
    fn global_core_options_path_prefers_the_configured_file() {
        let scratch = Scratch::new("global-options");
        let config_dir = scratch.dir.join("RetroArch/config");
        std::fs::create_dir_all(&config_dir).unwrap();
        let host_config = config_dir.join("retroarch.cfg");
        std::fs::write(&host_config, "").unwrap();
        let default_path = config_dir.join("retroarch-core-options.cfg");
        std::fs::write(&default_path, "fbneo-socd = \"3\"\n").unwrap();
        assert_eq!(
            global_core_options_path(Some(&host_config), None, None),
            Some(default_path)
        );

        let configured = scratch.dir.join("custom-options.cfg");
        std::fs::write(&configured, "fbneo-socd = \"3\"\n").unwrap();
        assert_eq!(
            global_core_options_path(Some(&host_config), configured.to_str(), None),
            Some(configured)
        );
    }

    #[test]
    fn resolve_core_options_source_honors_a_global_config() {
        let scratch = Scratch::new("source-global");
        let global = scratch.dir.join("global.cfg");
        std::fs::write(&global, "fbneo-socd = \"3\"\n").unwrap();
        let host_config = scratch.dir.join("retroarch.cfg");
        std::fs::write(
            &host_config,
            format!(
                "global_core_options = \"true\"\ncore_options_path = \"{}\"\n",
                global.display()
            ),
        )
        .unwrap();
        let resolved = resolve_core_options_source(
            Path::new("/opt/RetroArch/retroarch"),
            Some(&host_config),
            &scratch.dir.join("sfiii3nr1.zip"),
            None,
        );
        assert_eq!(resolved, Some(global));
    }

    #[test]
    fn resolve_core_options_source_finds_the_per_core_options() {
        let scratch = Scratch::new("source-per-core");
        let config_dir = scratch.dir.join("config");
        std::fs::create_dir_all(config_dir.join("FinalBurn Neo")).unwrap();
        let per_core = config_dir.join("FinalBurn Neo/FinalBurn Neo.opt");
        std::fs::write(&per_core, "fbneo-socd = \"3\"\n").unwrap();
        let host_config = config_dir.join("retroarch.cfg");
        std::fs::write(&host_config, "game_specific_options = \"true\"\n").unwrap();

        let resolved = resolve_core_options_source_in(
            std::slice::from_ref(&config_dir),
            Some(&host_config),
            &scratch.dir.join("sfiii3nr1.zip"),
            None,
        );
        assert_eq!(resolved, Some(per_core));
    }

    #[test]
    fn resolve_core_options_source_prefers_a_game_specific_file() {
        let scratch = Scratch::new("source-game");
        let config_dir = scratch.dir.join("config");
        let core_dir = config_dir.join("FinalBurn Neo");
        std::fs::create_dir_all(&core_dir).unwrap();
        std::fs::write(core_dir.join("FinalBurn Neo.opt"), "fbneo-socd = \"3\"\n").unwrap();
        let game = core_dir.join("sfiii3nr1.opt");
        std::fs::write(&game, "fbneo-socd = \"0\"\n").unwrap();
        let host_config = config_dir.join("retroarch.cfg");
        std::fs::write(&host_config, "game_specific_options = \"true\"\n").unwrap();

        let resolved = resolve_core_options_source_in(
            std::slice::from_ref(&config_dir),
            Some(&host_config),
            &scratch.dir.join("sfiii3nr1.zip"),
            None,
        );
        assert_eq!(resolved, Some(game));
    }
}
