use std::time::Duration;

pub const NETPLAY_EVENT_LIMIT: usize = 32;
pub const RETROARCH_DEFAULT_PORT: u16 = 55435;
pub const RETROARCH_COMMAND_TIMEOUT: Duration = Duration::from_millis(500);
pub const SET_POLL: Duration = Duration::from_millis(500);
pub const HOST_STATE_WAIT: Duration = Duration::from_secs(10);
pub const STOP_GRACE: Duration = Duration::from_secs(3);
pub const DEFAULT_FIRST_TO: u8 = 2;
pub const ROM_NAME: &str = "sfiii3nr1";
