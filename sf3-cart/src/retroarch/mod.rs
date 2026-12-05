#[allow(dead_code)]
pub(crate) mod command;
pub(crate) mod core;
mod hotkeys;
mod spec;
#[cfg(test)]
mod test_support;

use crate::constants;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub(crate) use spec::sanitize_value;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Role {
    P1,
    P2,
    Spectator,
}

impl Role {
    pub fn key(self) -> &'static str {
        match self {
            Role::P1 => "p1",
            Role::P2 => "p2",
            Role::Spectator => "spectator",
        }
    }

    pub fn side(self) -> Option<u8> {
        self.default_player_slot().map(|slot| slot - 1)
    }

    pub fn default_player_slot(self) -> Option<u8> {
        match self {
            Role::P1 => Some(1),
            Role::P2 => Some(2),
            Role::Spectator => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct RetroArchInput {
    pub up: String,
    pub down: String,
    pub left: String,
    pub right: String,
    pub light_punch: String,
    pub medium_punch: String,
    pub heavy_punch: String,
    pub light_kick: String,
    pub medium_kick: String,
    pub heavy_kick: String,
    pub start: String,
    pub coin: String,
}

impl Default for RetroArchInput {
    fn default() -> Self {
        Self {
            up: "space".into(),
            down: "s".into(),
            left: "a".into(),
            right: "d".into(),
            light_punch: "u".into(),
            medium_punch: "i".into(),
            heavy_punch: "o".into(),
            light_kick: "j".into(),
            medium_kick: "k".into(),
            heavy_kick: "l".into(),
            start: "num1".into(),
            coin: "num5".into(),
        }
    }
}

impl RetroArchInput {
    pub fn key_values(&self) -> [&str; 12] {
        [
            &self.up,
            &self.down,
            &self.left,
            &self.right,
            &self.light_punch,
            &self.medium_punch,
            &self.heavy_punch,
            &self.light_kick,
            &self.medium_kick,
            &self.heavy_kick,
            &self.start,
            &self.coin,
        ]
    }
}

#[derive(Debug, Clone)]
pub struct LaunchSpec {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub cwd: PathBuf,
}

#[derive(Debug, Clone)]
pub struct MatchRequest<'a> {
    pub role: Role,
    /// The player seat this instance intends to occupy: `Some(1)`/`Some(2)`, or `None` for the
    /// role's default (`P1` -> 1, `P2` -> 2, `Spectator` -> none). The seat does **not** choose
    /// the input bind prefix — RetroArch netplay reads the local keyboard from the first local
    /// device, i.e. `input_player1_*` — it selects which device the host requests.
    pub player_slot: Option<u8>,
    pub rom_path: &'a Path,
    pub peer_ip: &'a str,
    pub start_as_spectator: bool,
    pub nickname: &'a str,
}

impl MatchRequest<'_> {
    pub fn seat(&self) -> crate::util::Result<Option<u8>> {
        match self.player_slot {
            Some(slot @ (1 | 2)) => Ok(Some(slot)),
            Some(other) => Err(format!("invalid player slot {other}: expected 1 or 2").into()),
            None => Ok(self.role.default_player_slot()),
        }
    }
}

/// The per-machine choices that shape a launch, read from the cartridge's settings.
#[derive(Debug, Clone)]
pub struct Options {
    pub program: PathBuf,
    pub port: u16,
    pub command_port: u16,
    pub mute_spectators: bool,
    pub keep_muted: bool,
    pub isolated_config: bool,
    pub fullscreen: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            program: PathBuf::from(core::DEFAULT_PROGRAM),
            port: constants::RETROARCH_DEFAULT_PORT,
            command_port: 0,
            mute_spectators: true,
            keep_muted: false,
            isolated_config: false,
            fullscreen: false,
        }
    }
}

pub struct RetroArch {
    program: PathBuf,
    core: PathBuf,
    port: u16,
    command_port: u16,
    overrides_dir: PathBuf,
    mute_spectators: bool,
    keep_muted: bool,
    max_ping_ms: u32,
    isolated_config: bool,
    fullscreen: bool,
    autoconfig_dir: Option<PathBuf>,
    host_config: Option<PathBuf>,
    core_dir: Option<PathBuf>,
    input: RetroArchInput,
    input_enabled: bool,
}

impl RetroArch {
    /// `core` is the frozen FBNeo core under its canonical file name; `overrides_dir` is this
    /// instance's own writable folder (one per member, so two instances on one machine never
    /// share session files).
    pub fn new(options: &Options, core: PathBuf, overrides_dir: PathBuf) -> Self {
        let home = crate::util::home_dir();
        let program = options.program.clone();
        let autoconfig_dir = core::resolve_autoconfig_dir(&program, home.as_deref());
        let host_config = core::resolve_host_config(&program, home.as_deref());
        let core_dir =
            core::resolve_retroarch_core_dir(host_config.as_deref(), &program, home.as_deref());
        Self {
            program,
            core,
            port: options.port,
            command_port: options.command_port,
            overrides_dir,
            mute_spectators: options.mute_spectators,
            keep_muted: options.keep_muted,
            max_ping_ms: 0,
            isolated_config: options.isolated_config,
            fullscreen: options.fullscreen,
            autoconfig_dir,
            host_config,
            core_dir,
            input: RetroArchInput::default(),
            input_enabled: true,
        }
    }

    pub fn command_port(&self) -> u16 {
        self.command_port
    }

    pub fn core_dir(&self) -> Option<&Path> {
        self.core_dir.as_deref()
    }

    pub fn core(&self) -> &Path {
        &self.core
    }

    pub fn check_installed(&self) -> crate::util::Result<()> {
        if !(self.program.is_file() || crate::util::path_program_on_path(&self.program)) {
            return Err(format!(
                "RetroArch not found at {} — install RetroArch or set it in the cartridge's settings",
                self.program.display()
            )
            .into());
        }
        if !self.core.is_file() {
            return Err(format!("FBNeo core not found at {}", self.core.display()).into());
        }
        Ok(())
    }

    pub fn spec(&self, request: &MatchRequest) -> crate::util::Result<LaunchSpec> {
        if !request.rom_path.is_file() {
            return Err(format!("ROM not found: {}", request.rom_path.display()).into());
        }
        let nickname = sanitize_value(request.nickname);
        let seat = request.seat()?;
        std::fs::create_dir_all(&self.overrides_dir)
            .map_err(|err| format!("cannot create {}: {err}", self.overrides_dir.display()))?;
        let overrides = spec::write_overrides(
            self,
            request.role,
            seat,
            &nickname,
            request.start_as_spectator,
            request.rom_path,
        )?;
        let base_config = spec::write_base_config(self)?;
        let args = spec::launch_args(&spec::Args {
            core: &self.core,
            rom_path: request.rom_path,
            overrides: &overrides,
            base_config: base_config.as_deref(),
            role: request.role,
            peer: request.peer_ip,
            port: self.port,
            nickname: &nickname,
        });
        Ok(LaunchSpec {
            program: self.program.clone(),
            args,
            cwd: request
                .rom_path
                .parent()
                .map(Path::to_path_buf)
                .unwrap_or_else(|| PathBuf::from(".")),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_explicit_seat_overrides_the_role_default() {
        let rom = Path::new("/tmp/sfiii3nr1.zip");
        let mut request = MatchRequest {
            role: Role::P2,
            player_slot: Some(1),
            rom_path: rom,
            peer_ip: "100.64.0.2",
            start_as_spectator: false,
            nickname: "player-one",
        };
        assert_eq!(request.seat().unwrap(), Some(1));

        request.player_slot = None;
        assert_eq!(request.seat().unwrap(), Some(2));

        request.player_slot = Some(0);
        assert!(request.seat().is_err());
        request.player_slot = Some(3);
        assert!(request.seat().is_err());
    }

    #[test]
    fn the_default_input_preset_binds_coin_and_start() {
        let input = RetroArchInput::default();
        assert_eq!(input.start, "num1");
        assert_eq!(input.coin, "num5");
        assert_eq!(input.key_values().len(), 12);
    }
}
