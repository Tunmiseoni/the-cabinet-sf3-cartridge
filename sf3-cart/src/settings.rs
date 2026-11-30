use crate::constants;
use crate::retroarch::Options;
use serde_json::{Map, Value};
use std::path::PathBuf;

/// The SOCD choices as the cartridge's settings screen shows them, with the FBNeo preset each
/// one selects.
pub const SOCD_CHOICES: [(&str, &str); 7] = [
    ("Simultaneous Neutral", "neutral"),
    ("Last Input Priority (8 Way)", "last8"),
    ("Last Input Priority (4 Way)", "last4"),
    ("First Input Priority", "first"),
    ("Up Priority", "up"),
    ("Down Priority", "down"),
    ("Disabled", "disabled"),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostSeat {
    Player(u8),
    Spectate,
}

#[derive(Debug, Clone)]
pub struct Settings {
    pub rom: PathBuf,
    pub first_to: u8,
    pub host_seat: HostSeat,
    pub options: Options,
}

fn text<'a>(settings: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
    settings
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
}

fn flag(settings: &Map<String, Value>, key: &str) -> bool {
    settings.get(key).and_then(Value::as_bool).unwrap_or(false)
}

impl Settings {
    pub fn parse(settings: &Map<String, Value>) -> crate::util::Result<Self> {
        let rom_dir = text(settings, "rom_dir").ok_or("set the ROM folder first")?;
        let rom = PathBuf::from(rom_dir).join(format!("{}.zip", constants::ROM_NAME));
        let first_to = match text(settings, "first_to") {
            Some(value) => value
                .parse::<u8>()
                .map_err(|_| format!("\"{value}\" is not a number of games"))?,
            None => constants::DEFAULT_FIRST_TO,
        };
        let host_seat = match text(settings, "host_seat") {
            None | Some("Player 1") => HostSeat::Player(1),
            Some("Player 2") => HostSeat::Player(2),
            Some("Spectate") => HostSeat::Spectate,
            Some(other) => return Err(format!("unknown host seat \"{other}\"").into()),
        };
        let socd = match text(settings, "socd") {
            None => "neutral",
            Some(label) => SOCD_CHOICES
                .iter()
                .find(|(choice, _)| *choice == label)
                .map(|(_, preset)| *preset)
                .ok_or_else(|| format!("unknown SOCD choice \"{label}\""))?,
        };
        let port = match text(settings, "netplay_port") {
            Some(value) => value
                .parse::<u16>()
                .ok()
                .filter(|port| *port > 0)
                .ok_or_else(|| format!("\"{value}\" is not a port number"))?,
            None => constants::RETROARCH_DEFAULT_PORT,
        };
        let mut options = Options {
            port,
            mute_spectators: !flag(settings, "spectator_sound"),
            isolated_config: flag(settings, "isolated_config"),
            socd: socd.to_string(),
            ..Options::default()
        };
        if let Some(program) = text(settings, "retroarch") {
            options.program = PathBuf::from(program);
        }
        Ok(Self {
            rom,
            first_to: first_to.clamp(1, 9),
            host_seat,
            options,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn map(value: Value) -> Map<String, Value> {
        value.as_object().unwrap().clone()
    }

    #[test]
    fn the_defaults_match_the_old_app() {
        let settings = Settings::parse(&map(json!({"rom_dir": "/roms"}))).unwrap();
        assert_eq!(settings.rom, PathBuf::from("/roms/sfiii3nr1.zip"));
        assert_eq!(settings.first_to, 2);
        assert_eq!(settings.host_seat, HostSeat::Player(1));
        assert_eq!(settings.options.port, 55435);
        assert!(settings.options.mute_spectators);
        assert!(!settings.options.isolated_config);
        assert_eq!(settings.options.socd, "neutral");
    }

    #[test]
    fn every_setting_is_read() {
        let settings = Settings::parse(&map(json!({
            "rom_dir": "/roms",
            "retroarch": "/opt/retroarch",
            "first_to": "3",
            "host_seat": "Spectate",
            "socd": "Last Input Priority (8 Way)",
            "netplay_port": "55500",
            "spectator_sound": true,
            "isolated_config": true,
        })))
        .unwrap();
        assert_eq!(settings.options.program, PathBuf::from("/opt/retroarch"));
        assert_eq!(settings.first_to, 3);
        assert_eq!(settings.host_seat, HostSeat::Spectate);
        assert_eq!(settings.options.socd, "last8");
        assert_eq!(settings.options.port, 55500);
        assert!(!settings.options.mute_spectators);
        assert!(settings.options.isolated_config);
    }

    #[test]
    fn bad_values_are_refused() {
        assert!(Settings::parse(&Map::new()).is_err());
        for (key, value) in [
            ("first_to", "lots"),
            ("host_seat", "Player 3"),
            ("socd", "Sideways"),
            ("netplay_port", "0"),
        ] {
            let mut settings = map(json!({"rom_dir": "/roms"}));
            settings.insert(key.to_string(), json!(value));
            assert!(Settings::parse(&settings).is_err(), "{key} = {value}");
        }
    }
}
