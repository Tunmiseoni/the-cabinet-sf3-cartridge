use super::core;
use super::hotkeys;
use super::RetroArch;
use crate::retroarch::RetroArchInput;
use crate::retroarch::Role;
use std::path::{Path, PathBuf};

pub(super) struct Args<'a> {
    pub core: &'a Path,
    pub rom_path: &'a Path,
    pub overrides: &'a Path,
    pub base_config: Option<&'a Path>,
    pub role: Role,
    pub peer: &'a str,
    pub port: u16,
    pub nickname: &'a str,
}

pub(super) fn launch_args(args: &Args) -> Vec<String> {
    let mut argv = vec![
        "-L".to_string(),
        args.core.to_string_lossy().to_string(),
        args.rom_path.to_string_lossy().to_string(),
    ];
    if let Some(base) = args.base_config {
        argv.push("-c".to_string());
        argv.push(base.to_string_lossy().to_string());
    }
    argv.push("--appendconfig".to_string());
    argv.push(args.overrides.to_string_lossy().to_string());
    // RetroArch emits the `[Netplay]` lines the observer parses (`Got connection from`,
    // `joined as player N`, `disconnected`) only at verbose verbosity, so this is not optional:
    // without it the lobby's seats and queue never populate. See `netplay.rs`.
    argv.push("--verbose".to_string());
    match args.role {
        Role::P1 => argv.push("-H".to_string()),
        Role::P2 | Role::Spectator => {
            argv.push("-C".to_string());
            argv.push(args.peer.to_string());
        }
    }
    argv.push("--port".to_string());
    argv.push(args.port.to_string());
    argv.push("--nick".to_string());
    argv.push(args.nickname.to_string());
    argv
}

pub(super) fn overrides_path(overrides_dir: &Path, role: Role) -> PathBuf {
    overrides_dir.join(format!("netplay-{}.cfg", role.key()))
}

pub(super) fn core_options_path(overrides_dir: &Path, role: Role) -> PathBuf {
    overrides_dir.join(role.key()).join("core-options.cfg")
}

/// FBNeo's `fbneo-socd` value for Simultaneous Neutral, the one rule for every machine: the core
/// resolves both players' input on each machine, so different values would desync.
const SOCD_NEUTRAL: &str = "1";

/// The `key = "value"` name of a config line, ignoring comments and blanks.
fn line_key(line: &str) -> Option<&str> {
    let line = line.trim();
    if line.is_empty() || line.starts_with('#') {
        return None;
    }
    line.split_once('=').map(|(name, _)| name.trim())
}

/// Write the session core-options file: the FBNeo SOCD setting pinned to the Cabinet preset, plus
/// the player's own options so a Cabinet launch does not silently reset their DIPs and the like.
/// The pin goes first and any `fbneo-socd` in the source is dropped, so it always wins.
fn write_core_options(
    provider: &RetroArch,
    role: Role,
    rom_path: &Path,
) -> crate::util::Result<PathBuf> {
    let source = core::resolve_core_options_source(
        &provider.program,
        provider.host_config.as_deref(),
        rom_path,
        crate::util::home_dir().as_deref(),
    );
    let raw = source
        .as_deref()
        .and_then(|path| std::fs::read_to_string(path).ok());
    if let (Some(path), Some(_)) = (source.as_deref(), raw.as_deref()) {
        log::debug!(target: "retroarch", "core options merged from {}", path.display());
    }
    let content = merge_core_options(raw.as_deref());

    let path = core_options_path(&provider.overrides_dir, role);
    std::fs::write(&path, &content)
        .map_err(|err| format!("cannot write {}: {err}", path.display()))?;
    log::debug!(target: "retroarch", "core options {}:\n{}", path.display(), content);
    Ok(path)
}

/// Put the SOCD pin ahead of the player's own options, dropping their `fbneo-socd` so the pin is
/// the first (and only) match RetroArch's config reader finds.
fn merge_core_options(source: Option<&str>) -> String {
    let mut content = format!("fbneo-socd = \"{SOCD_NEUTRAL}\"\n");
    if let Some(raw) = source {
        for line in raw.lines() {
            if line_key(line) == Some("fbneo-socd") {
                continue;
            }
            content.push_str(line);
            content.push('\n');
        }
    }
    content
}

/// The 12 preset keys mapped to their FBNeo Classic RetroPad bind suffix.
fn preset_binds(input: &RetroArchInput) -> [(&'static str, &'static str, &str); 12] {
    [
        ("up", "Up", &input.up),
        ("down", "Down", &input.down),
        ("left", "Left", &input.left),
        ("right", "Right", &input.right),
        ("y", "Light Punch", &input.light_punch),
        ("x", "Medium Punch", &input.medium_punch),
        ("l", "Heavy Punch", &input.heavy_punch),
        ("b", "Light Kick", &input.light_kick),
        ("a", "Medium Kick", &input.medium_kick),
        ("r", "Heavy Kick", &input.heavy_kick),
        ("start", "Start", &input.start),
        ("select", "Coin", &input.coin),
    ]
}

/// Write the keyboard preset for a seated instance. RetroArch netplay reads a participant's local
/// input from the *first local device of the matching type* (`get_self_input_state` in
/// `network/netplay/netplay_frontend.c`), not from the player slot it was assigned, so the
/// keyboard always has to be on `input_player1_*`. The seat is independent of the connect
/// direction, so both host and client bind here; a seat-2 instance also keeps the
/// `input_player2_*` binds as a hedge. A spectator binds too: it sends no input while it watches,
/// and a rotation can seat it later without a relaunch, when it must coin in with the preset.
fn write_preset_binds(
    content: &mut String,
    input: &RetroArchInput,
    seat: Option<u8>,
) -> crate::util::Result<()> {
    let mut prefixes: Vec<&str> = vec!["input_player1"];
    if seat == Some(2) {
        prefixes.push("input_player2");
    }
    for prefix in prefixes {
        for (suffix, label, key) in preset_binds(input) {
            let key = key.trim();
            if !hotkeys::is_valid_key(key) {
                return Err(format!("invalid RetroArch key \"{key}\" for {label}").into());
            }
            content.push_str(&format!(
                "{prefix}_{suffix} = \"{}\"\n",
                sanitize_value(key)
            ));
        }
    }
    Ok(())
}

/// Copy the host's system files (BIOS, samples, cheats) into the session system dir once, so
/// repointing `system_directory` away from the host location does not lose them. Best-effort:
/// a failure is logged and the launch continues with an empty dir.
fn seed_system_dir(host_config: Option<&Path>, home: Option<&Path>, dest: &Path) {
    let already_seeded = std::fs::read_dir(dest).is_ok_and(|mut entries| entries.next().is_some());
    if already_seeded {
        return;
    }
    let Some(source) = core::resolve_host_system_dir(host_config, home) else {
        return;
    };
    if source == dest || !source.is_dir() {
        return;
    }
    match copy_dir_all(&source, dest) {
        Ok(()) => log::info!("seeded the session system dir from {}", source.display()),
        Err(err) => log::warn!(
            "cannot seed the session system dir from {}: {err}",
            source.display()
        ),
    }
}

fn copy_dir_all(source: &Path, dest: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dest)?;
    for entry in std::fs::read_dir(source)? {
        let entry = entry?;
        let dest_path = dest.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_dir_all(&entry.path(), &dest_path)?;
        } else {
            std::fs::copy(entry.path(), &dest_path)?;
        }
    }
    Ok(())
}

pub(super) fn write_overrides(
    provider: &RetroArch,
    role: Role,
    seat: Option<u8>,
    nickname: &str,
    start_as_spectator: bool,
    rom_path: &Path,
) -> crate::util::Result<PathBuf> {
    let dir = provider.overrides_dir.join(role.key());
    let saves = dir.join("saves");
    let states = dir.join("states");
    let logs = dir.join("logs");
    let playlists = dir.join("playlists");
    let screenshots = dir.join("screenshots");
    let cache = dir.join("cache");
    let records = dir.join("records");
    // The BIOS/samples dir is shared across roles so every seat resolves the same system files.
    let system = provider.overrides_dir.join("system");
    for writable in [
        &saves,
        &states,
        &logs,
        &playlists,
        &screenshots,
        &cache,
        &records,
        &system,
    ] {
        std::fs::create_dir_all(writable)
            .map_err(|err| format!("cannot create {}: {err}", writable.display()))?;
    }
    seed_system_dir(
        provider.host_config.as_deref(),
        crate::util::home_dir().as_deref(),
        &system,
    );

    let mut content = String::new();
    content.push_str("config_save_on_exit = \"false\"\n");
    content.push_str(&format!("video_fullscreen = \"{}\"\n", provider.fullscreen));
    // No title bar, so a Cabinet in cabinet mode shows the whole game. Windows and Linux honour
    // it; RetroArch on macOS (1.22) keeps its title bar regardless.
    content.push_str("video_window_show_decorations = \"false\"\n");
    // macOS: pin MoltenVK for the session. RetroArch's Metal driver is broken on
    // Apple Silicon + macOS 26 (~8 fps; libretro/RetroArch#18442), and a
    // menu-selected driver is not persisted (`config_save_on_exit = "false"`), so
    // the host config can hide that RetroArch is running Metal. Linux/Windows keep
    // the user's driver.
    if cfg!(target_os = "macos") {
        content.push_str("video_driver = \"vulkan\"\n");
    }
    content.push_str("pause_nonactive = \"false\"\n");
    content.push_str("netplay_nat_traversal = \"false\"\n");
    content.push_str("netplay_public_announce = \"false\"\n");
    content.push_str("netplay_check_frames = \"600\"\n");
    // Newer RetroArch skips the core-info savestate gate when this is set. Harmless on builds that
    // predate the setting (unknown keys are ignored); the real fix is placing the core where
    // RetroArch scans it. See core::ensure_core_visible.
    content.push_str("core_info_savestate_bypass = \"true\"\n");
    content.push_str("netplay_ping_show = \"true\"\n");
    content.push_str("netplay_allow_slaves = \"true\"\n");
    content.push_str("netplay_require_slaves = \"false\"\n");
    content.push_str("netplay_max_connections = \"8\"\n");
    content.push_str("network_cmd_enable = \"true\"\n");
    content.push_str(&format!(
        "network_cmd_port = \"{}\"\n",
        provider.command_port
    ));
    content.push_str("input_libretro_device_p1 = \"5\"\n");
    content.push_str("input_libretro_device_p2 = \"5\"\n");
    // The seat a participant actually takes is chosen by which device it requests; the input
    // bind prefix does not select it. Only the host asks explicitly, so its "play as" choice is
    // honored; a client leaves this unset and RetroArch assigns it the first free device.
    if role == Role::P1 {
        if let Some(host_seat) = seat {
            content.push_str(&format!(
                "netplay_request_device_p1 = \"{}\"\n",
                host_seat == 1
            ));
            content.push_str(&format!(
                "netplay_request_device_p2 = \"{}\"\n",
                host_seat == 2
            ));
        }
    }
    if provider.input_enabled {
        write_preset_binds(&mut content, &provider.input, seat)?;
        let host_cfg = if provider.isolated_config {
            None
        } else {
            provider.host_config.as_deref()
        };
        for config_key in hotkeys::colliding_hotkeys(host_cfg, &provider.input) {
            content.push_str(&format!("{config_key} = \"nul\"\n"));
        }
    }
    // Point RetroArch at our session core-options file. Without `global_core_options` a per-core
    // `.opt` wins over `core_options_path`, and a per-game `.opt` wins over that, so both have to
    // be turned off for the SOCD pin to apply.
    let core_options = write_core_options(provider, role, rom_path)?;
    content.push_str("global_core_options = \"true\"\n");
    content.push_str("game_specific_options = \"false\"\n");
    content.push_str(&format!(
        "core_options_path = \"{}\"\n",
        core_options.display()
    ));
    content.push_str(&format!("netplay_ip_port = \"{}\"\n", provider.port));
    content.push_str(&format!("netplay_nickname = \"{}\"\n", nickname));
    if provider.max_ping_ms > 0 {
        content.push_str(&format!(
            "netplay_max_ping = \"{}\"\n",
            provider.max_ping_ms
        ));
    }
    content.push_str("savestate_auto_load = \"false\"\n");
    content.push_str(&format!("savefile_directory = \"{}\"\n", saves.display()));
    content.push_str(&format!("savestate_directory = \"{}\"\n", states.display()));
    // Keep every other writable path under the app-managed dir too. Unhandled, RetroArch falls
    // back to the host config or its own defaults — on macOS several of those are
    // `~/Documents/RetroArch/...`, which a Cabinet session should never touch.
    content.push_str(&format!("system_directory = \"{}\"\n", system.display()));
    content.push_str(&format!("cache_directory = \"{}\"\n", cache.display()));
    content.push_str(&format!("log_dir = \"{}\"\n", logs.display()));
    content.push_str(&format!(
        "playlist_directory = \"{}\"\n",
        playlists.display()
    ));
    content.push_str(&format!(
        "content_history_path = \"{}\"\n",
        playlists.join("content_history.lpl").display()
    ));
    content.push_str(&format!("runtime_log_directory = \"{}\"\n", logs.display()));
    content.push_str(&format!(
        "screenshot_directory = \"{}\"\n",
        screenshots.display()
    ));
    // Recording and the auxiliary history/favorites files are never used in a Cabinet session,
    // but their host-configured paths can still point at `~/Documents/RetroArch`, so pin them
    // too — otherwise RetroArch recreates the folder the first time one is written.
    content.push_str(&format!(
        "recording_output_directory = \"{}\"\n",
        records.display()
    ));
    content.push_str(&format!(
        "recording_config_directory = \"{}\"\n",
        records.display()
    ));
    content.push_str(&format!(
        "content_favorites_path = \"{}\"\n",
        playlists.join("content_favorites.lpl").display()
    ));
    content.push_str(&format!(
        "content_image_history_path = \"{}\"\n",
        playlists.join("content_image_history.lpl").display()
    ));
    content.push_str(&format!(
        "content_music_history_path = \"{}\"\n",
        playlists.join("content_music_history.lpl").display()
    ));
    content.push_str(&format!(
        "content_video_history_path = \"{}\"\n",
        playlists.join("content_video_history.lpl").display()
    ));
    if role == Role::Spectator || start_as_spectator {
        content.push_str("netplay_start_as_spectator = \"true\"\n");
    }
    if provider.keep_muted || (role == Role::Spectator && provider.mute_spectators) {
        content.push_str("audio_mute_enable = \"true\"\n");
    }

    let path = overrides_path(&provider.overrides_dir, role);
    std::fs::write(&path, &content)
        .map_err(|err| format!("cannot write {}: {err}", path.display()))?;
    log::debug!(target: "retroarch", "appendconfig {}:\n{}", path.display(), content);
    Ok(path)
}

pub(super) fn base_config_path(overrides_dir: &Path) -> PathBuf {
    overrides_dir.join("base.cfg")
}

pub(super) fn write_base_config(provider: &RetroArch) -> crate::util::Result<Option<PathBuf>> {
    if !provider.isolated_config {
        return Ok(None);
    }
    std::fs::create_dir_all(&provider.overrides_dir)
        .map_err(|err| format!("cannot create {}: {err}", provider.overrides_dir.display()))?;

    let mut content = String::new();
    content.push_str("config_save_on_exit = \"false\"\n");
    content.push_str("savestate_auto_load = \"false\"\n");
    // The base config loads before the per-role appendconfig, so pin the shared dirs here too:
    // an isolated session must never fall back to RetroArch's own defaults, several of which
    // live under `~/Documents/RetroArch` on macOS. The appendconfig repoints the per-role
    // paths on top of these.
    let system = provider.overrides_dir.join("system");
    let cache = provider.overrides_dir.join("cache-shared");
    for writable in [&system, &cache] {
        std::fs::create_dir_all(writable)
            .map_err(|err| format!("cannot create {}: {err}", writable.display()))?;
    }
    seed_system_dir(
        provider.host_config.as_deref(),
        crate::util::home_dir().as_deref(),
        &system,
    );
    content.push_str(&format!("system_directory = \"{}\"\n", system.display()));
    content.push_str(&format!("cache_directory = \"{}\"\n", cache.display()));
    if let Some(dir) = &provider.autoconfig_dir {
        content.push_str(&format!("input_autoconfig_dir = \"{}\"\n", dir.display()));
    }

    let path = base_config_path(&provider.overrides_dir);
    std::fs::write(&path, &content)
        .map_err(|err| format!("cannot write {}: {err}", path.display()))?;
    log::debug!(target: "retroarch", "base config {}:\n{}", path.display(), content);
    Ok(Some(path))
}

pub(crate) fn sanitize_value(value: &str) -> String {
    value.replace(['"', '\n', '\r'], "")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::retroarch::core::DEFAULT_PROGRAM;
    use crate::retroarch::test_support::{provider, request, Scratch};

    #[test]
    fn p1_spec_hosts_on_loopback_port() {
        let scratch = Scratch::new("p1");
        let rom = scratch.rom();
        let spec = provider(&scratch)
            .spec(&request(Role::P1, &rom, "100.64.0.2"))
            .unwrap();
        assert_eq!(spec.program, PathBuf::from(DEFAULT_PROGRAM));
        assert_eq!(
            spec.args,
            vec![
                "-L",
                "/app/cores/fbneo_libretro.dylib",
                rom.to_str().unwrap(),
                "--appendconfig",
                scratch
                    .dir
                    .join("cfg")
                    .join("netplay-p1.cfg")
                    .to_str()
                    .unwrap(),
                "--verbose",
                "-H",
                "--port",
                "55435",
                "--nick",
                "spike",
            ]
        );
    }

    #[test]
    fn p2_spec_connects_to_the_peer() {
        let scratch = Scratch::new("p2");
        let rom = scratch.rom();
        let spec = provider(&scratch)
            .spec(&request(Role::P2, &rom, "100.64.0.2"))
            .unwrap();
        assert_eq!(
            spec.args,
            vec![
                "-L",
                "/app/cores/fbneo_libretro.dylib",
                rom.to_str().unwrap(),
                "--appendconfig",
                scratch
                    .dir
                    .join("cfg")
                    .join("netplay-p2.cfg")
                    .to_str()
                    .unwrap(),
                "--verbose",
                "-C",
                "100.64.0.2",
                "--port",
                "55435",
                "--nick",
                "spike",
            ]
        );
    }

    #[test]
    fn spectator_spec_connects_and_sets_the_spectator_flag() {
        let scratch = Scratch::new("spec");
        let rom = scratch.rom();
        let provider = provider(&scratch);
        let spec = provider
            .spec(&request(Role::Spectator, &rom, "100.64.0.2"))
            .unwrap();
        let connect = spec.args.iter().position(|arg| arg == "-C").unwrap();
        assert_eq!(spec.args[connect + 1], "100.64.0.2");
        let overrides =
            std::fs::read_to_string(overrides_path(&provider.overrides_dir, Role::Spectator))
                .unwrap();
        assert!(overrides.contains("netplay_start_as_spectator = \"true\""));
        provider
            .spec(&request(Role::P2, &rom, "100.64.0.2"))
            .unwrap();
        let player =
            std::fs::read_to_string(overrides_path(&provider.overrides_dir, Role::P2)).unwrap();
        assert!(!player.contains("netplay_start_as_spectator"));
    }

    #[test]
    fn overrides_disable_pause_and_never_touch_the_user_config() {
        let scratch = Scratch::new("overrides");
        let rom = scratch.rom();
        provider(&scratch)
            .spec(&request(Role::P1, &rom, "100.64.0.2"))
            .unwrap();
        let overrides =
            std::fs::read_to_string(scratch.dir.join("cfg").join("netplay-p1.cfg")).unwrap();
        assert!(overrides.contains("pause_nonactive = \"false\""));
        assert!(overrides.contains("config_save_on_exit = \"false\""));
        assert!(overrides.contains("netplay_nat_traversal = \"false\""));
        assert!(overrides.contains("core_info_savestate_bypass = \"true\""));
        assert!(overrides.contains("input_libretro_device_p1 = \"5\""));
        assert!(overrides.contains("input_libretro_device_p2 = \"5\""));
        assert!(overrides.contains("savestate_auto_load = \"false\""));
    }

    #[test]
    fn macos_sessions_pin_a_known_good_video_driver() {
        let scratch = Scratch::new("video-driver");
        let rom = scratch.rom();
        let provider = provider(&scratch);
        provider
            .spec(&request(Role::P1, &rom, "100.64.0.2"))
            .unwrap();
        let content = overrides(&provider, Role::P1);
        if cfg!(target_os = "macos") {
            assert!(content.contains("video_driver = \"vulkan\""));
        } else {
            assert!(!content.contains("video_driver"));
        }
    }

    #[test]
    fn sessions_start_windowed_unless_fullscreen_is_chosen() {
        let scratch = Scratch::new("fullscreen");
        let rom = scratch.rom();
        let mut provider = provider(&scratch);
        provider
            .spec(&request(Role::P1, &rom, "100.64.0.2"))
            .unwrap();
        assert!(overrides(&provider, Role::P1).contains("video_fullscreen = \"false\""));
        provider.fullscreen = true;
        provider
            .spec(&request(Role::P1, &rom, "100.64.0.2"))
            .unwrap();
        assert!(overrides(&provider, Role::P1).contains("video_fullscreen = \"true\""));
    }

    #[test]
    fn a_host_can_start_as_a_non_playing_spectator() {
        let scratch = Scratch::new("host-spectating");
        let rom = scratch.rom();
        let provider = provider(&scratch);
        let mut request = request(Role::P1, &rom, "100.64.0.2");
        request.start_as_spectator = true;
        let spec = provider.spec(&request).unwrap();
        assert!(spec.args.iter().any(|arg| arg == "-H"));
        let content = overrides(&provider, Role::P1);
        assert!(content.contains("netplay_start_as_spectator = \"true\""));
        assert!(!content.contains("audio_mute_enable"));
    }

    #[test]
    fn command_interface_is_enabled_on_the_instance_port() {
        let scratch = Scratch::new("command-port");
        let rom = scratch.rom();
        let provider = provider(&scratch);
        for role in [Role::P1, Role::P2, Role::Spectator] {
            provider.spec(&request(role, &rom, "100.64.0.2")).unwrap();
            let content = overrides(&provider, role);
            assert!(content.contains("network_cmd_enable = \"true\""));
            assert!(content.contains("video_window_show_decorations = \"false\""));
            assert!(
                content.contains("network_cmd_port = \"55355\""),
                "wrong command port for {role:?}: {content}"
            );
        }
    }

    #[test]
    fn always_launches_verbose_so_netplay_is_observable() {
        let scratch = Scratch::new("verbose-on");
        let rom = scratch.rom();
        let provider = provider(&scratch);
        let spec = provider
            .spec(&request(Role::P1, &rom, "100.64.0.2"))
            .unwrap();
        assert!(spec.args.iter().any(|arg| arg == "--verbose"));
    }

    #[test]
    fn missing_rom_fails_before_launching() {
        let scratch = Scratch::new("missing");
        let rom = scratch.dir.join("nope.zip");
        assert!(provider(&scratch)
            .spec(&request(Role::P1, &rom, "100.64.0.2"))
            .is_err());
    }

    #[test]
    fn spectator_audio_is_muted_by_default() {
        let scratch = Scratch::new("mute-on");
        let rom = scratch.rom();
        let provider = provider(&scratch);
        provider
            .spec(&request(Role::Spectator, &rom, "100.64.0.2"))
            .unwrap();
        let overrides =
            std::fs::read_to_string(overrides_path(&provider.overrides_dir, Role::Spectator))
                .unwrap();
        assert!(overrides.contains("audio_mute_enable = \"true\""));
    }

    #[test]
    fn spectator_audio_can_be_left_on() {
        let scratch = Scratch::new("mute-off");
        let rom = scratch.rom();
        let mut provider = provider(&scratch);
        provider.mute_spectators = false;
        provider
            .spec(&request(Role::Spectator, &rom, "100.64.0.2"))
            .unwrap();
        let overrides =
            std::fs::read_to_string(overrides_path(&provider.overrides_dir, Role::Spectator))
                .unwrap();
        assert!(!overrides.contains("audio_mute_enable"));
    }

    #[test]
    fn players_are_never_muted() {
        let scratch = Scratch::new("mute-player");
        let rom = scratch.rom();
        let provider = provider(&scratch);
        provider
            .spec(&request(Role::P1, &rom, "100.64.0.2"))
            .unwrap();
        let overrides =
            std::fs::read_to_string(overrides_path(&provider.overrides_dir, Role::P1)).unwrap();
        assert!(!overrides.contains("audio_mute_enable"));
    }

    #[test]
    fn keep_muted_mutes_every_role() {
        let scratch = Scratch::new("mute-kept");
        let rom = scratch.rom();
        let mut provider = provider(&scratch);
        provider.keep_muted = true;
        provider.mute_spectators = false;
        for role in [Role::P1, Role::P2, Role::Spectator] {
            provider.spec(&request(role, &rom, "100.64.0.2")).unwrap();
            assert!(
                overrides(&provider, role).contains("audio_mute_enable = \"true\""),
                "{role:?} was not muted"
            );
        }
    }

    #[test]
    fn max_ping_is_emitted_only_when_set() {
        let scratch = Scratch::new("max-ping");
        let rom = scratch.rom();
        let mut provider = provider(&scratch);
        provider.max_ping_ms = 150;
        provider
            .spec(&request(Role::P1, &rom, "100.64.0.2"))
            .unwrap();
        let overrides =
            std::fs::read_to_string(overrides_path(&provider.overrides_dir, Role::P1)).unwrap();
        assert!(overrides.contains("netplay_max_ping = \"150\""));

        provider.max_ping_ms = 0;
        provider
            .spec(&request(Role::P2, &rom, "100.64.0.2"))
            .unwrap();
        let overrides =
            std::fs::read_to_string(overrides_path(&provider.overrides_dir, Role::P2)).unwrap();
        assert!(!overrides.contains("netplay_max_ping"));
    }

    #[test]
    fn isolated_config_adds_a_base_config_with_the_autoconfig_dir() {
        let scratch = Scratch::new("isolated");
        let rom = scratch.rom();
        let autoconfig = scratch.dir.join("user-autoconfig");
        std::fs::create_dir_all(&autoconfig).unwrap();
        let mut provider = provider(&scratch);
        provider.isolated_config = true;
        provider.autoconfig_dir = Some(autoconfig.clone());

        let spec = provider
            .spec(&request(Role::P1, &rom, "100.64.0.2"))
            .unwrap();
        let base = base_config_path(&provider.overrides_dir);
        let flag = spec.args.iter().position(|arg| arg == "-c").unwrap();
        assert_eq!(spec.args[flag + 1], base.to_str().unwrap());
        let append = spec
            .args
            .iter()
            .position(|arg| arg == "--appendconfig")
            .unwrap();
        assert!(flag < append);

        let content = std::fs::read_to_string(&base).unwrap();
        assert!(content.contains(&format!(
            "input_autoconfig_dir = \"{}\"",
            autoconfig.display()
        )));
        assert!(content.contains("config_save_on_exit = \"false\""));
        assert!(content.contains("savestate_auto_load = \"false\""));
    }

    #[test]
    fn isolated_config_is_off_by_default() {
        let scratch = Scratch::new("not-isolated");
        let rom = scratch.rom();
        let provider = provider(&scratch);
        let spec = provider
            .spec(&request(Role::P1, &rom, "100.64.0.2"))
            .unwrap();
        assert!(!spec.args.iter().any(|arg| arg == "-c"));
        assert!(!base_config_path(&provider.overrides_dir).exists());
    }

    fn overrides(provider: &RetroArch, role: Role) -> String {
        std::fs::read_to_string(overrides_path(&provider.overrides_dir, role)).unwrap()
    }

    #[test]
    fn sessions_redirect_every_writable_dir_under_the_overrides_dir() {
        let scratch = Scratch::new("writable-dirs");
        let rom = scratch.rom();
        let provider = provider(&scratch);
        provider
            .spec(&request(Role::P1, &rom, "100.64.0.2"))
            .unwrap();
        let content = overrides(&provider, Role::P1);
        let root = scratch.dir.join("cfg");
        for (key, expected) in [
            ("savefile_directory", root.join("p1").join("saves")),
            ("savestate_directory", root.join("p1").join("states")),
            ("system_directory", root.join("system")),
            ("cache_directory", root.join("p1").join("cache")),
            ("log_dir", root.join("p1").join("logs")),
            ("playlist_directory", root.join("p1").join("playlists")),
            (
                "content_history_path",
                root.join("p1")
                    .join("playlists")
                    .join("content_history.lpl"),
            ),
            ("runtime_log_directory", root.join("p1").join("logs")),
            ("screenshot_directory", root.join("p1").join("screenshots")),
            (
                "recording_output_directory",
                root.join("p1").join("records"),
            ),
            (
                "recording_config_directory",
                root.join("p1").join("records"),
            ),
            (
                "content_favorites_path",
                root.join("p1")
                    .join("playlists")
                    .join("content_favorites.lpl"),
            ),
            (
                "content_image_history_path",
                root.join("p1")
                    .join("playlists")
                    .join("content_image_history.lpl"),
            ),
            (
                "content_music_history_path",
                root.join("p1")
                    .join("playlists")
                    .join("content_music_history.lpl"),
            ),
            (
                "content_video_history_path",
                root.join("p1")
                    .join("playlists")
                    .join("content_video_history.lpl"),
            ),
        ] {
            assert!(
                content.contains(&format!("{key} = \"{}\"", expected.display())),
                "missing or mispointed {key}:\n{content}"
            );
        }
        assert!(
            !content.contains("Documents"),
            "a session still references Documents:\n{content}"
        );
    }

    #[test]
    fn the_host_system_dir_seeds_the_session_system_dir() {
        let scratch = Scratch::new("seed-system");
        let rom = scratch.rom();
        let host_system = scratch.dir.join("host-system/fbneo");
        std::fs::create_dir_all(&host_system).unwrap();
        std::fs::write(host_system.join("neogeo.zip"), b"bios").unwrap();
        let host_cfg = scratch.dir.join("retroarch.cfg");
        std::fs::write(
            &host_cfg,
            format!(
                "system_directory = \"{}\"\n",
                scratch.dir.join("host-system").display()
            ),
        )
        .unwrap();
        let mut provider = provider(&scratch);
        provider.host_config = Some(host_cfg);
        provider
            .spec(&request(Role::P1, &rom, "100.64.0.2"))
            .unwrap();

        let seeded = scratch.dir.join("cfg/system/fbneo/neogeo.zip");
        assert_eq!(std::fs::read(&seeded).unwrap(), b"bios");
    }

    #[test]
    fn an_existing_session_system_dir_is_left_alone() {
        let scratch = Scratch::new("seed-system-keep");
        let rom = scratch.rom();
        let existing = scratch.dir.join("cfg/system/fbneo");
        std::fs::create_dir_all(&existing).unwrap();
        std::fs::write(existing.join("keep.zip"), b"ours").unwrap();
        let host_system = scratch.dir.join("host-system");
        std::fs::create_dir_all(&host_system).unwrap();
        std::fs::write(host_system.join("theirs.zip"), b"theirs").unwrap();
        let host_cfg = scratch.dir.join("retroarch.cfg");
        std::fs::write(
            &host_cfg,
            format!("system_directory = \"{}\"\n", host_system.display()),
        )
        .unwrap();
        let mut provider = provider(&scratch);
        provider.host_config = Some(host_cfg);
        provider
            .spec(&request(Role::P1, &rom, "100.64.0.2"))
            .unwrap();

        assert_eq!(std::fs::read(existing.join("keep.zip")).unwrap(), b"ours");
        assert!(!scratch.dir.join("cfg/system/theirs.zip").exists());
    }

    #[test]
    fn preset_binds_are_written_for_each_player_role() {
        let scratch = Scratch::new("preset-roles");
        let rom = scratch.rom();
        let provider = provider(&scratch);
        provider
            .spec(&request(Role::P1, &rom, "100.64.0.2"))
            .unwrap();
        let p1 = overrides(&provider, Role::P1);
        assert!(p1.contains("input_player1_up = \"space\""));
        assert!(p1.contains("input_player1_y = \"u\""));
        assert!(p1.contains("input_player1_x = \"i\""));
        assert!(p1.contains("input_player1_l = \"o\""));
        assert!(p1.contains("input_player1_b = \"j\""));
        assert!(p1.contains("input_player1_a = \"k\""));
        assert!(p1.contains("input_player1_r = \"l\""));
        assert!(p1.contains("input_player1_start = \"num1\""));
        assert!(p1.contains("input_player1_select = \"num5\""));
        assert!(!p1.contains("input_player2_"));
        assert!(p1.contains("netplay_request_device_p1 = \"true\""));
        assert!(p1.contains("netplay_request_device_p2 = \"false\""));

        provider
            .spec(&request(Role::P2, &rom, "100.64.0.2"))
            .unwrap();
        let p2 = overrides(&provider, Role::P2);
        assert!(p2.contains("input_player1_y = \"u\""));
        assert!(p2.contains("input_player2_y = \"u\""));
        assert!(!p2.contains("netplay_request_device"));

        provider
            .spec(&request(Role::Spectator, &rom, "100.64.0.2"))
            .unwrap();
        let spectator = overrides(&provider, Role::Spectator);
        assert!(spectator.contains("input_player1_select = \"num5\""));
        assert!(!spectator.contains("input_player2_"));
        assert!(!spectator.contains("netplay_request_device"));
    }

    #[test]
    fn a_client_seated_as_player_one_binds_player_one() {
        let scratch = Scratch::new("seat-client-p1");
        let rom = scratch.rom();
        let provider = provider(&scratch);
        let mut request = request(Role::P2, &rom, "100.64.0.2");
        request.player_slot = Some(1);
        let spec = provider.spec(&request).unwrap();
        let connect = spec.args.iter().position(|arg| arg == "-C").unwrap();
        assert_eq!(spec.args[connect + 1], "100.64.0.2");
        let content = overrides(&provider, Role::P2);
        assert!(content.contains("input_player1_y = \"u\""));
        assert!(!content.contains("input_player2_"));
        assert!(!content.contains("netplay_request_device"));
    }

    #[test]
    fn a_client_seated_as_player_two_binds_both_prefixes_without_requesting_a_device() {
        let scratch = Scratch::new("seat-client-p2");
        let rom = scratch.rom();
        let provider = provider(&scratch);
        let mut request = request(Role::P2, &rom, "100.64.0.2");
        request.player_slot = Some(2);
        provider.spec(&request).unwrap();
        let content = overrides(&provider, Role::P2);
        assert!(content.contains("input_player1_y = \"u\""));
        assert!(content.contains("input_player2_y = \"u\""));
        assert!(!content.contains("netplay_request_device"));
    }

    #[test]
    fn a_host_seated_as_player_two_requests_the_second_device() {
        let scratch = Scratch::new("seat-host-p2");
        let rom = scratch.rom();
        let provider = provider(&scratch);
        let mut request = request(Role::P1, &rom, "100.64.0.2");
        request.player_slot = Some(2);
        let spec = provider.spec(&request).unwrap();
        assert!(spec.args.iter().any(|arg| arg == "-H"));
        let content = overrides(&provider, Role::P1);
        assert!(content.contains("input_player1_y = \"u\""));
        assert!(content.contains("input_player2_y = \"u\""));
        assert!(content.contains("netplay_request_device_p1 = \"false\""));
        assert!(content.contains("netplay_request_device_p2 = \"true\""));
    }

    #[test]
    fn a_host_seated_as_player_one_plays_instead_of_spectating() {
        let scratch = Scratch::new("seat-host-p1");
        let rom = scratch.rom();
        let provider = provider(&scratch);
        let mut request = request(Role::P1, &rom, "100.64.0.2");
        request.player_slot = Some(1);
        let spec = provider.spec(&request).unwrap();
        assert!(spec.args.iter().any(|arg| arg == "-H"));
        let content = overrides(&provider, Role::P1);
        assert!(content.contains("input_player1_y = \"u\""));
        assert!(!content.contains("netplay_start_as_spectator"));
        assert!(content.contains("netplay_request_device_p1 = \"true\""));
        assert!(content.contains("netplay_request_device_p2 = \"false\""));
    }

    #[test]
    fn an_invalid_seat_is_rejected() {
        let scratch = Scratch::new("seat-invalid");
        let rom = scratch.rom();
        let mut request = request(Role::P2, &rom, "100.64.0.2");
        request.player_slot = Some(7);
        assert!(provider(&scratch).spec(&request).is_err());
    }

    #[test]
    fn preset_is_omitted_when_disabled() {
        let scratch = Scratch::new("preset-off");
        let rom = scratch.rom();
        let mut provider = provider(&scratch);
        provider.input_enabled = false;
        provider
            .spec(&request(Role::P1, &rom, "100.64.0.2"))
            .unwrap();
        let content = overrides(&provider, Role::P1);
        assert!(!content.contains("input_player1_y"));
        assert!(!content.contains("input_cheat_toggle = \"nul\""));
        assert!(content.contains("netplay_request_device_p1 = \"true\""));
    }

    #[test]
    fn colliding_hotkeys_are_neutralized_and_others_preserved() {
        let scratch = Scratch::new("preset-hotkeys");
        let rom = scratch.rom();
        let provider = provider(&scratch);
        provider
            .spec(&request(Role::P1, &rom, "100.64.0.2"))
            .unwrap();
        let content = overrides(&provider, Role::P1);
        for key in [
            "input_toggle_fast_forward",
            "input_hold_fast_forward",
            "input_frame_advance",
            "input_cheat_toggle",
            "input_netplay_game_watch",
        ] {
            assert!(
                content.contains(&format!("{key} = \"nul\"")),
                "not neutralized: {key}"
            );
        }
        assert!(!content.contains("input_save_state = \"nul\""));
        assert!(!content.contains("input_screenshot = \"nul\""));
    }

    #[test]
    fn the_host_config_controls_which_hotkeys_are_neutralized() {
        let scratch = Scratch::new("preset-hostcfg");
        let rom = scratch.rom();
        let host_cfg = scratch.dir.join("retroarch.cfg");
        std::fs::write(&host_cfg, "input_toggle_fast_forward = \"backslash\"\n").unwrap();
        let mut provider = provider(&scratch);
        provider.host_config = Some(host_cfg);
        provider
            .spec(&request(Role::P1, &rom, "100.64.0.2"))
            .unwrap();
        let content = overrides(&provider, Role::P1);
        assert!(!content.contains("input_toggle_fast_forward = \"nul\""));
        assert!(content.contains("input_hold_fast_forward = \"nul\""));
    }

    #[test]
    fn isolated_config_ignores_the_host_config_for_hotkeys() {
        let scratch = Scratch::new("preset-isolated-hotkeys");
        let rom = scratch.rom();
        let host_cfg = scratch.dir.join("retroarch.cfg");
        std::fs::write(&host_cfg, "input_toggle_fast_forward = \"backslash\"\n").unwrap();
        let mut provider = provider(&scratch);
        provider.host_config = Some(host_cfg);
        provider.isolated_config = true;
        provider
            .spec(&request(Role::P1, &rom, "100.64.0.2"))
            .unwrap();
        let content = overrides(&provider, Role::P1);
        assert!(content.contains("input_toggle_fast_forward = \"nul\""));
    }

    #[test]
    fn an_invalid_preset_key_is_rejected() {
        let scratch = Scratch::new("preset-invalid");
        let rom = scratch.rom();
        let mut provider = provider(&scratch);
        provider.input.heavy_kick = "1".to_string();
        assert!(provider
            .spec(&request(Role::P1, &rom, "100.64.0.2"))
            .is_err());
    }

    fn core_options(provider: &RetroArch, role: Role) -> String {
        std::fs::read_to_string(core_options_path(&provider.overrides_dir, role)).unwrap()
    }

    #[test]
    fn a_session_points_retroarch_at_our_core_options_and_pins_simultaneous_neutral() {
        let scratch = Scratch::new("socd-default");
        let rom = scratch.rom();
        let provider = provider(&scratch);
        provider
            .spec(&request(Role::P1, &rom, "100.64.0.2"))
            .unwrap();

        let path = core_options_path(&provider.overrides_dir, Role::P1);
        let content = overrides(&provider, Role::P1);
        assert!(content.contains("global_core_options = \"true\""));
        assert!(content.contains("game_specific_options = \"false\""));
        assert!(content.contains(&format!("core_options_path = \"{}\"", path.display())));
        assert!(core_options(&provider, Role::P1).starts_with("fbneo-socd = \"1\"\n"));
    }

    #[test]
    fn simultaneous_neutral_reaches_every_role() {
        let scratch = Scratch::new("socd-roles");
        let rom = scratch.rom();
        let provider = provider(&scratch);
        for role in [Role::P1, Role::P2, Role::Spectator] {
            provider.spec(&request(role, &rom, "100.64.0.2")).unwrap();
            let content = core_options(&provider, role);
            assert!(
                content.starts_with("fbneo-socd = \"1\"\n"),
                "wrong socd for {role:?}: {content}"
            );
        }
    }

    #[test]
    fn merging_keeps_the_players_options_and_replaces_their_socd() {
        let merged = merge_core_options(Some(
            "fbneo-samplerate = \"48000\"\nfbneo-socd = \"3\"\nfbneo-hiscores = \"enabled\"\n",
        ));
        assert_eq!(
            merged,
            "fbneo-socd = \"1\"\nfbneo-samplerate = \"48000\"\nfbneo-hiscores = \"enabled\"\n"
        );
        assert_eq!(merge_core_options(None), "fbneo-socd = \"1\"\n");
    }

    #[test]
    fn a_configured_global_core_options_file_is_preserved() {
        let scratch = Scratch::new("socd-global");
        let rom = scratch.rom();
        let global = scratch.dir.join("global-core-options.cfg");
        std::fs::write(
            &global,
            "fbneo-dipswitch-sfiii3nr1-Region = \"Japan\"\nfbneo-socd = \"3\"\n",
        )
        .unwrap();
        let host_cfg = scratch.dir.join("retroarch.cfg");
        std::fs::write(
            &host_cfg,
            format!(
                "global_core_options = \"true\"\ncore_options_path = \"{}\"\n",
                global.display()
            ),
        )
        .unwrap();
        let mut provider = provider(&scratch);
        provider.host_config = Some(host_cfg);
        provider
            .spec(&request(Role::P1, &rom, "100.64.0.2"))
            .unwrap();

        let content = core_options(&provider, Role::P1);
        assert!(content.starts_with("fbneo-socd = \"1\"\n"));
        assert!(content.contains("fbneo-dipswitch-sfiii3nr1-Region = \"Japan\""));
        assert!(!content.contains("fbneo-socd = \"3\""));
    }
}
