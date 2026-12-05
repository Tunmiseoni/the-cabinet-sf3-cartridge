use crate::retroarch::command;

/// The cartridge's copy of RetroArch's mute state. `MUTE` toggles, so the command is sent only
/// when the seat calls for the other state, and the copy flips only once RetroArch was told.
/// With `keep_muted` every seat calls for silence, so seat changes never send anything.
#[derive(Debug)]
pub(crate) struct Mute {
    mute_spectators: bool,
    keep_muted: bool,
    muted: bool,
}

impl Mute {
    pub(crate) fn new(mute_spectators: bool, keep_muted: bool) -> Self {
        Self {
            mute_spectators,
            keep_muted,
            muted: false,
        }
    }

    /// A new RetroArch starts muted when sound is kept off, or when it was launched as a
    /// spectator and spectators are muted.
    pub(crate) fn launched(&mut self, as_spectator: bool) {
        self.muted = self.keep_muted || (self.mute_spectators && as_spectator);
    }

    pub(crate) fn wants_muted(&self, slot: Option<u8>) -> bool {
        self.keep_muted || (self.mute_spectators && slot.is_none())
    }

    /// Follow a seat change: mute on stepping out to spectate, unmute on stepping in to play.
    pub(crate) fn follow_seat(&mut self, slot: Option<u8>, command_port: u16) {
        let wanted = self.wants_muted(slot);
        if wanted == self.muted {
            return;
        }
        match command::toggle_mute(command_port) {
            Ok(()) => {
                log::info!(
                    "{} RetroArch's sound (seat {slot:?})",
                    if wanted { "muting" } else { "unmuting" }
                );
                self.muted = wanted;
            }
            Err(err) => log::warn!("cannot toggle RetroArch's sound: {err}"),
        }
    }

    #[cfg(test)]
    pub(crate) fn is_muted(&self) -> bool {
        self.muted
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{Ipv4Addr, UdpSocket};
    use std::time::Duration;

    struct FakeRetroArch(UdpSocket);

    impl FakeRetroArch {
        fn new() -> Self {
            let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
            socket
                .set_read_timeout(Some(Duration::from_millis(200)))
                .unwrap();
            Self(socket)
        }

        fn port(&self) -> u16 {
            self.0.local_addr().unwrap().port()
        }

        fn received(&self) -> Vec<String> {
            let mut commands = Vec::new();
            let mut buffer = [0u8; 64];
            while let Ok(len) = self.0.recv(&mut buffer) {
                commands.push(String::from_utf8_lossy(&buffer[..len]).trim().to_string());
            }
            commands
        }
    }

    #[test]
    fn a_muted_spectator_who_steps_in_is_unmuted_once() {
        let retroarch = FakeRetroArch::new();
        let mut mute = Mute::new(true, false);
        mute.launched(true);
        assert!(mute.is_muted());

        mute.follow_seat(Some(2), retroarch.port());
        mute.follow_seat(Some(2), retroarch.port());
        assert!(!mute.is_muted());
        assert_eq!(retroarch.received(), vec!["MUTE"]);
    }

    #[test]
    fn a_player_who_steps_out_is_muted_and_unmuted_again_on_its_next_turn() {
        let retroarch = FakeRetroArch::new();
        let mut mute = Mute::new(true, false);
        mute.launched(false);
        assert!(!mute.is_muted());

        mute.follow_seat(None, retroarch.port());
        assert!(mute.is_muted());
        mute.follow_seat(None, retroarch.port());
        mute.follow_seat(Some(1), retroarch.port());
        assert!(!mute.is_muted());
        assert_eq!(retroarch.received(), vec!["MUTE", "MUTE"]);
    }

    #[test]
    fn nothing_is_sent_when_spectators_have_sound() {
        let retroarch = FakeRetroArch::new();
        let mut mute = Mute::new(false, false);
        mute.launched(true);
        assert!(!mute.is_muted());

        mute.follow_seat(Some(2), retroarch.port());
        mute.follow_seat(None, retroarch.port());
        assert!(!mute.is_muted());
        assert!(retroarch.received().is_empty());
    }

    #[test]
    fn kept_muted_sends_nothing_on_seat_changes() {
        let retroarch = FakeRetroArch::new();
        let mut mute = Mute::new(true, true);
        mute.launched(false);
        assert!(mute.is_muted());

        mute.follow_seat(None, retroarch.port());
        mute.follow_seat(Some(1), retroarch.port());
        mute.follow_seat(None, retroarch.port());
        assert!(mute.is_muted());
        assert!(retroarch.received().is_empty());
    }

    #[test]
    fn a_relaunch_resets_the_copy_to_the_new_instance() {
        let mut mute = Mute::new(true, false);
        mute.launched(true);
        mute.launched(false);
        assert!(!mute.is_muted());
        mute.launched(true);
        assert!(mute.is_muted());
    }
}
