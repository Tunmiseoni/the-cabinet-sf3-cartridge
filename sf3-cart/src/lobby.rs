use crate::netplay::NetplayInfo;
use crate::sets::{plan_rotation, Rotation, Seats, SetScore};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub(crate) enum LobbyPhase {
    #[default]
    Waiting,
    Playing,
}

/// The host's view of the room, published as its `state.public` and read by every member as
/// `member.state`. Seats, queue and rotation are keyed by netplay nickname, the identity the
/// host's netplay log reports; `nicks` maps each nickname back to its member id.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Lobby {
    pub host_nick: String,
    pub first_to: u8,
    pub phase: LobbyPhase,
    pub players: u8,
    pub spectators: u8,
    /// The seat the host chose to play, if it plays. Kept as the host's declared intent; the live
    /// occupant of each slot is `seats`.
    pub host_seat: Option<u8>,
    /// The netplay nickname holding each player slot (`[P1, P2]`), as the host observes it.
    #[serde(default)]
    pub seats: [Option<String>; 2],
    /// Netplay nicknames waiting for a player slot, longest-waiting first.
    #[serde(default)]
    pub queue: Vec<String>,
    /// The set in progress. A win is a whole game (first to two rounds); the set is first to N.
    #[serde(default)]
    pub set: SetScore,
    /// The set-end rotation each machine should act on once, if a spectator is waiting.
    #[serde(default)]
    pub rotation: Option<Rotation>,
    /// The incoming player whose coin the game is still waiting for: the rotation has seated them
    /// but the game reads their seat as game-driven, so the next match cannot start until they
    /// coin in.
    #[serde(default)]
    pub awaiting_coin: Option<String>,
    #[serde(default)]
    pub nicks: std::collections::BTreeMap<String, String>,
    pub revision: u64,
}

impl Lobby {
    /// A new lobby with the host already in its chosen seat, so a joiner that reads the lobby
    /// before the host's netplay log reports the seat does not ask for it.
    pub(crate) fn new(host_nick: impl Into<String>, first_to: u8, host_seat: Option<u8>) -> Self {
        let host_nick = host_nick.into();
        let mut lobby = Self {
            host_nick: host_nick.clone(),
            first_to,
            phase: LobbyPhase::Waiting,
            players: 0,
            spectators: 0,
            host_seat,
            seats: [None, None],
            queue: Vec::new(),
            set: SetScore::default(),
            rotation: None,
            awaiting_coin: None,
            nicks: Default::default(),
            revision: 0,
        };
        if let Some(seat) = host_seat {
            let mut seats = Seats::default();
            seats.set(seat, Some(host_nick));
            lobby.set_seats(&seats);
        }
        lobby
    }

    pub(crate) fn bump(&mut self) {
        self.revision = self.revision.wrapping_add(1);
    }

    /// Replace the seated players and the waiting queue, then refresh the derived counters.
    pub(crate) fn set_seats(&mut self, seats: &Seats) {
        if self.seats == seats.slots && self.queue == seats.queue {
            return;
        }
        self.seats = seats.slots.clone();
        self.queue = seats.queue.clone();
        self.bump();
        self.refresh_occupancy();
    }

    pub(crate) fn set_score(&mut self, score: SetScore) {
        if self.set == score {
            return;
        }
        self.set = score;
        self.bump();
    }

    pub(crate) fn set_rotation(&mut self, rotation: Rotation) {
        self.rotation = Some(rotation);
        self.bump();
    }

    /// Name the player whose coin the game is waiting for, or clear it once the coin lands.
    pub(crate) fn set_awaiting_coin(&mut self, nick: Option<String>) {
        if self.awaiting_coin == nick {
            return;
        }
        self.awaiting_coin = nick;
        self.bump();
    }

    pub(crate) fn set_nicks(&mut self, nicks: std::collections::BTreeMap<String, String>) {
        if self.nicks == nicks {
            return;
        }
        self.nicks = nicks;
        self.bump();
    }

    /// Recompute `players`/`spectators`/`phase` from the live seat map and queue.
    pub(crate) fn refresh_occupancy(&mut self) {
        let players = self.seats.iter().filter(|slot| slot.is_some()).count() as u8;
        let spectators = self.queue.len() as u8;
        let phase = if players >= 2 {
            LobbyPhase::Playing
        } else {
            LobbyPhase::Waiting
        };
        if self.players == players && self.spectators == spectators && self.phase == phase {
            return;
        }
        self.players = players;
        self.spectators = spectators;
        self.phase = phase;
        self.bump();
    }

    /// The live seat map / queue, as a `Seats` value for the rotation logic.
    pub(crate) fn seats(&self) -> Seats {
        Seats {
            slots: self.seats.clone(),
            queue: self.queue.clone(),
        }
    }

    /// Rebuild the seats and queue from the host instance's netplay log.
    pub(crate) fn observe_netplay(&mut self, info: &NetplayInfo) {
        let own_nick = self.host_nick.clone();
        let mut seats = Seats::default();
        if let Some(slot) = info.self_player {
            seats.set(slot, Some(own_nick.clone()));
        }
        for player in &info.players {
            seats.set(player.player, Some(player.nick.clone()));
        }
        for nick in &info.waiting {
            if seats.slot_of(nick).is_none() {
                seats.enqueue(nick.clone());
            }
        }
        self.set_seats(&seats);
    }

    pub(crate) fn announce_rotation(&mut self, winner_slot: u8) -> Option<Rotation> {
        let rotation = plan_rotation(&self.seats(), winner_slot, self.revision.wrapping_add(1))?;
        self.set_rotation(rotation.clone());
        Some(rotation)
    }

    pub(crate) fn to_public(&self) -> serde_json::Value {
        serde_json::json!({ "lobby": self })
    }

    pub(crate) fn from_public(state: &serde_json::Value) -> Option<Self> {
        serde_json::from_value(state.get("lobby")?.clone()).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::netplay::NetplayPlayer;

    /// `waiting` is the connected spectators in the order they started waiting; `connections` is
    /// the same set in connection order unless a test overrides it.
    fn info(self_player: Option<u8>, players: &[(&str, u8)], waiting: &[&str]) -> NetplayInfo {
        let waiting: Vec<String> = waiting.iter().map(|nick| (*nick).to_string()).collect();
        NetplayInfo {
            self_player,
            players: players
                .iter()
                .map(|(nick, player)| NetplayPlayer {
                    nick: (*nick).to_string(),
                    player: *player,
                    ping_ms: None,
                })
                .collect(),
            connections: waiting.clone(),
            waiting,
            ..NetplayInfo::default()
        }
    }

    fn lobby() -> Lobby {
        Lobby::new("player-one", 2, Some(1))
    }

    #[test]
    fn a_new_lobby_seats_the_host_and_waits() {
        let lobby = lobby();
        assert_eq!(lobby.phase, LobbyPhase::Waiting);
        assert_eq!(lobby.players, 1);
        assert_eq!(lobby.seats[0].as_deref(), Some("player-one"));
        assert_eq!(lobby.host_seat, Some(1));
        let spectating = Lobby::new("player-one", 2, None);
        assert_eq!(spectating.seats, [None, None]);
        assert_eq!(spectating.revision, 0);
    }

    #[test]
    fn a_host_playing_seat_two_leaves_seat_one_free() {
        let lobby = Lobby::new("player-one", 2, Some(2));
        assert_eq!(lobby.seats, [None, Some("player-one".to_string())]);
    }

    #[test]
    fn seats_drive_the_phase_and_bump_the_revision() {
        let mut lobby = Lobby::new("player-one", 2, None);
        let mut seats = Seats::default();
        seats.set(1, Some("player-one".into()));
        lobby.set_seats(&seats);
        assert_eq!(lobby.phase, LobbyPhase::Waiting);
        assert_eq!(lobby.players, 1);
        let revision = lobby.revision;

        seats.set(2, Some("player-two".into()));
        seats.enqueue("player-three".into());
        lobby.set_seats(&seats);
        assert_eq!(lobby.phase, LobbyPhase::Playing);
        assert_eq!(lobby.players, 2);
        assert_eq!(lobby.spectators, 1);
        assert!(lobby.revision > revision);
    }

    #[test]
    fn setting_identical_seats_does_not_bump_the_revision() {
        let mut lobby = Lobby::new("player-one", 2, None);
        let mut seats = Seats::default();
        seats.set(1, Some("player-one".into()));
        lobby.set_seats(&seats);
        let revision = lobby.revision;
        lobby.set_seats(&seats);
        assert_eq!(lobby.revision, revision);
    }

    #[test]
    fn the_score_is_tracked_and_bumps_the_revision() {
        let mut lobby = lobby();
        let before = lobby.revision;
        lobby.set_score(SetScore {
            p1_games: 1,
            ..Default::default()
        });
        assert_eq!(lobby.set.p1_games, 1);
        assert_eq!(lobby.revision, before + 1);
        lobby.set_score(SetScore {
            p1_games: 1,
            ..Default::default()
        });
        assert_eq!(lobby.revision, before + 1);
    }

    #[test]
    fn round_trips_through_the_public_state() {
        let mut lobby = Lobby::new("player-one", 3, Some(2));
        let mut seats = Seats::default();
        seats.set(1, Some("player-two".into()));
        seats.set(2, Some("player-one".into()));
        seats.enqueue("player-three".into());
        lobby.set_seats(&seats);
        lobby.set_rotation(Rotation {
            id: 9,
            loser_slot: 1,
            incoming: Some("player-three".into()),
        });
        lobby.set_awaiting_coin(Some("player-three".into()));
        let public = lobby.to_public();
        let json = serde_json::to_string(&public).unwrap();
        assert!(json.contains("\"phase\":\"playing\""));
        assert!(json.contains("\"firstTo\":3"));
        assert!(json.contains("\"hostSeat\":2"));
        assert!(json.contains("\"seats\":[\"player-two\",\"player-one\"]"));
        assert!(json.contains("\"queue\":[\"player-three\"]"));
        assert_eq!(
            public["lobby"]["rotation"],
            serde_json::json!({"id": 9, "loserSlot": 1, "incoming": "player-three"})
        );
        assert!(json.contains("\"awaitingCoin\":\"player-three\""));
        assert_eq!(Lobby::from_public(&public), Some(lobby));
        assert_eq!(Lobby::from_public(&serde_json::json!({"nick": "x"})), None);
    }

    #[test]
    fn netplay_observation_seats_the_host_and_players() {
        let mut lobby = lobby();
        lobby.observe_netplay(&info(Some(1), &[("player-two", 2)], &[]));
        assert_eq!(lobby.seats[0].as_deref(), Some("player-one"));
        assert_eq!(lobby.seats[1].as_deref(), Some("player-two"));
        assert!(lobby.queue.is_empty());
        assert_eq!(lobby.phase, LobbyPhase::Playing);
    }

    #[test]
    fn extra_connections_wait_in_the_order_they_started_waiting() {
        let mut lobby = lobby();
        lobby.observe_netplay(&info(
            Some(1),
            &[("player-two", 2)],
            &["watcher-a", "watcher-b"],
        ));
        assert_eq!(lobby.queue, vec!["watcher-a", "watcher-b"]);
        assert_eq!(lobby.spectators, 2);
    }

    #[test]
    fn a_rotated_out_loser_queues_behind_the_spectators_already_waiting() {
        // `player-two` connected first and lost the set, so it stepped out of seat 2 after
        // `watcher-a` had already been waiting: the queue head must stay `watcher-a`, otherwise
        // the next rotation would hand the seat straight back to the loser.
        let mut lobby = lobby();
        let mut info = info(Some(1), &[], &["watcher-a", "player-two"]);
        info.connections = vec!["player-two".into(), "watcher-a".into()];
        lobby.observe_netplay(&info);
        assert_eq!(lobby.queue, vec!["watcher-a", "player-two"]);
    }

    #[test]
    fn a_host_that_stepped_out_is_queued_and_rotates_back_in() {
        let mut lobby = lobby();
        lobby.observe_netplay(&info(
            None,
            &[("player-two", 1), ("player-three", 2)],
            &["player-one"],
        ));
        assert_eq!(lobby.queue, vec!["player-one"]);
        let rotation = lobby.announce_rotation(1).unwrap();
        assert_eq!(rotation.loser_slot, 2);
        assert_eq!(rotation.incoming.as_deref(), Some("player-one"));
    }

    #[test]
    fn announcing_a_rotation_names_the_loser_slot_and_queue_head() {
        let mut lobby = lobby();
        lobby.observe_netplay(&info(Some(1), &[("player-two", 2)], &["watcher-a"]));
        let rotation = lobby.announce_rotation(1).unwrap();
        assert_eq!(rotation.loser_slot, 2);
        assert_eq!(rotation.incoming.as_deref(), Some("watcher-a"));
        assert_eq!(lobby.rotation, Some(rotation));
    }

    #[test]
    fn announcing_a_rotation_without_a_queue_does_nothing() {
        let mut lobby = lobby();
        lobby.observe_netplay(&info(Some(1), &[("player-two", 2)], &[]));
        assert!(lobby.announce_rotation(2).is_none());
        assert!(lobby.rotation.is_none());
    }

    #[test]
    fn a_spectating_host_seats_joiners_one_then_two() {
        let mut lobby = Lobby::new("player-one", 2, None);
        lobby.observe_netplay(&info(None, &[("player-two", 1)], &["player-two"]));
        assert_eq!(lobby.seats[0].as_deref(), Some("player-two"));
    }

    #[test]
    fn successive_rotations_get_increasing_ids() {
        let mut lobby = lobby();
        lobby.observe_netplay(&info(Some(1), &[("player-two", 2)], &["watcher-a"]));
        let first = lobby.announce_rotation(1).unwrap();
        lobby.observe_netplay(&info(Some(1), &[("watcher-a", 2)], &["player-two"]));
        let second = lobby.announce_rotation(1).unwrap();
        assert!(second.id > first.id);
    }
}
