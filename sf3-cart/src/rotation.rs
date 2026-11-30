use crate::lobby::Lobby;
use crate::results::{self, HealthSnapshot};
use crate::retroarch::Role;

/// Pick a joiner's seat from the host's lobby: the first free seat, else spectate. Without a
/// lobby (the host has not published yet) occupancy is unknown, so assume the host holds seat 1.
pub(crate) fn assign_join(
    spectate: bool,
    requested: Option<u8>,
    lobby: Option<&Lobby>,
) -> crate::util::Result<(Role, Option<u8>)> {
    if spectate {
        return Ok((Role::Spectator, None));
    }
    if let Some(slot) = requested {
        if !(1..=2).contains(&slot) {
            return Err(format!("invalid player slot {slot}: expected 1 or 2").into());
        }
        return Ok((Role::P2, Some(slot)));
    }
    let Some(lobby) = lobby else {
        return Ok((Role::P2, Some(2)));
    };
    match lobby.seats.iter().position(|slot| slot.is_none()) {
        Some(index) => Ok((Role::P2, Some(index as u8 + 1))),
        None => Ok((Role::Spectator, None)),
    }
}

/// The incoming player's seat control byte says whether the game has seen their coin yet:
/// `Some(nick)` while the rotation's incoming holds the losing seat but the game still reads that
/// seat as game-driven (they have not coined in), and `None` once the coin flips it human — or
/// while the handover is still pending, when the seat is not yet theirs (docs/10-lobby-spike.md
/// §6 L16 in the-cabinet).
pub(crate) fn awaiting_coin(lobby: &Lobby, snapshot: &HealthSnapshot) -> Option<String> {
    let rotation = lobby.rotation.as_ref()?;
    let incoming = rotation.incoming.as_deref()?;
    let seat = rotation.loser_slot.checked_sub(1)? as usize;
    if lobby.seats.get(seat)?.as_deref() != Some(incoming) {
        return None;
    }
    let control = if rotation.loser_slot == 2 {
        snapshot.p2_control
    } else {
        snapshot.p1_control
    };
    (control != results::CONTROL_HUMAN).then(|| incoming.to_string())
}

/// Per-machine rotation bookkeeping: the last rotation acted on (or primed past), whether the
/// first lobby snapshot has been seen, and whether the wait for the losing seat to free has been
/// logged for the current rotation.
#[derive(Debug, Default)]
pub(crate) struct RotationState {
    pub last: Option<u64>,
    pub primed: bool,
    pub waiting_logged: bool,
}

/// Toggle this machine's own instance once per advertised rotation: the loser steps out, the
/// queue head steps in. The first lobby seen only primes the state, so an in-flight rotation at
/// join time is never acted on twice.
///
/// The incoming side waits until the lobby reports the losing seat actually free. A request sent
/// while the loser still holds the seat is granted the next free *input device* (device 2,
/// announced as "player 3"), not the losing seat, and that instance is then invisible to both the
/// game and the seat map.
pub(crate) fn reconcile_rotation(
    state: &mut RotationState,
    lobby: &Lobby,
    own_nick: &str,
    current_slot: &mut Option<u8>,
    command_port: u16,
) {
    let Some(rotation) = &lobby.rotation else {
        state.primed = true;
        return;
    };
    if !state.primed {
        state.last = Some(rotation.id);
        state.primed = true;
        return;
    }
    if state.last == Some(rotation.id) {
        return;
    }

    let is_incoming = rotation.incoming.as_deref() == Some(own_nick);
    let is_loser = *current_slot == Some(rotation.loser_slot);
    if !is_incoming && !is_loser {
        state.last = Some(rotation.id);
        return;
    }

    if is_incoming {
        let seats = lobby.seats();
        let occupant = rotation
            .loser_slot
            .checked_sub(1)
            .and_then(|index| seats.slots.get(index as usize))
            .and_then(|entry| entry.clone());
        match occupant.as_deref() {
            Some(nick) if nick == own_nick => {
                state.last = Some(rotation.id);
                return;
            }
            Some(_) => {
                if !state.waiting_logged {
                    log::info!(
                        "rotation {}: waiting for seat {} to free before stepping in",
                        rotation.id,
                        rotation.loser_slot
                    );
                    state.waiting_logged = true;
                }
                return;
            }
            None => {}
        }
    }

    match crate::retroarch::command::toggle_game_watch(command_port) {
        Ok(()) => {
            log::info!(
                "rotation {}: {own_nick} {}",
                rotation.id,
                if is_loser { "steps out" } else { "steps in" }
            );
            *current_slot = if is_loser {
                None
            } else {
                Some(rotation.loser_slot)
            };
            state.last = Some(rotation.id);
            state.waiting_logged = false;
        }
        Err(err) => log::warn!("cannot act on rotation {}: {err}", rotation.id),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sets::{Rotation, Seats};
    use std::net::UdpSocket;
    use std::time::Duration;

    fn lobby_with(pairs: &[(u8, &str)]) -> Lobby {
        let mut lobby = Lobby::new("player-one", 2, None);
        let mut seats = Seats::default();
        for (slot, nick) in pairs {
            seats.set(*slot, Some((*nick).to_string()));
        }
        lobby.set_seats(&seats);
        lobby
    }

    fn rotation(loser_slot: u8, incoming: &str) -> Lobby {
        let mut lobby = lobby_with(&[(1, "player-one"), (2, "player-two")]);
        lobby.set_rotation(Rotation {
            id: 3,
            loser_slot,
            incoming: Some(incoming.to_string()),
        });
        lobby
    }

    /// The lobby once the loser has stepped out: the losing seat is free and the rotation is
    /// still advertised, which is what the incoming acts on.
    fn freed_rotation(incoming: &str) -> Lobby {
        let mut lobby = lobby_with(&[(1, "player-one")]);
        lobby.set_rotation(Rotation {
            id: 3,
            loser_slot: 2,
            incoming: Some(incoming.to_string()),
        });
        lobby
    }

    /// The lobby once the incoming has taken the losing seat (the handover completed).
    fn seated_rotation(incoming: &str) -> Lobby {
        let mut lobby = lobby_with(&[(1, "player-one"), (2, incoming)]);
        lobby.set_rotation(Rotation {
            id: 3,
            loser_slot: 2,
            incoming: Some(incoming.to_string()),
        });
        lobby
    }

    /// What a member sees: the host's lobby after the trip through `state.public` and
    /// `member.state`.
    fn relayed(lobby: &Lobby) -> Lobby {
        let wire = serde_json::to_string(&lobby.to_public()).unwrap();
        Lobby::from_public(&serde_json::from_str(&wire).unwrap()).unwrap()
    }

    fn state_primed(last: Option<u64>) -> RotationState {
        RotationState {
            last,
            primed: true,
            waiting_logged: false,
        }
    }

    fn snapshot(p1_control: u8, p2_control: u8) -> HealthSnapshot {
        HealthSnapshot {
            p1_health: 0xA0,
            p2_health: 0xA0,
            rounds: 0,
            phase: results::PHASE_LIVE,
            p1_control,
            p2_control,
        }
    }

    fn expect_toggle() -> (u16, std::thread::JoinHandle<()>) {
        let server = UdpSocket::bind(("127.0.0.1", 0)).unwrap();
        let port = server.local_addr().unwrap().port();
        let handle = std::thread::spawn(move || {
            let mut buffer = [0u8; 64];
            let (len, _) = server.recv_from(&mut buffer).unwrap();
            assert_eq!(&buffer[..len], b"NETPLAY_GAME_WATCH\n");
        });
        (port, handle)
    }

    fn silent_port(wait: Duration) -> (UdpSocket, u16) {
        let server = UdpSocket::bind(("127.0.0.1", 0)).unwrap();
        server.set_read_timeout(Some(wait)).unwrap();
        let port = server.local_addr().unwrap().port();
        (server, port)
    }

    #[test]
    fn the_first_player_joins_on_seat_one() {
        let lobby = lobby_with(&[]);
        assert_eq!(
            assign_join(false, None, Some(&lobby)).unwrap(),
            (Role::P2, Some(1))
        );
    }

    #[test]
    fn a_joiner_avoids_a_playing_hosts_seat() {
        assert_eq!(
            assign_join(false, None, Some(&lobby_with(&[(1, "player-one")]))).unwrap(),
            (Role::P2, Some(2))
        );
        assert_eq!(
            assign_join(false, None, Some(&lobby_with(&[(2, "player-one")]))).unwrap(),
            (Role::P2, Some(1))
        );
    }

    #[test]
    fn a_full_lobby_joins_as_a_spectator_instead_of_erroring() {
        let full = lobby_with(&[(1, "player-one"), (2, "player-two")]);
        assert_eq!(
            assign_join(false, None, Some(&full)).unwrap(),
            (Role::Spectator, None)
        );
        assert_eq!(
            assign_join(true, None, Some(&full)).unwrap(),
            (Role::Spectator, None)
        );
    }

    #[test]
    fn without_the_hosts_lobby_a_joiner_takes_seat_two() {
        assert_eq!(assign_join(false, None, None).unwrap(), (Role::P2, Some(2)));
    }

    #[test]
    fn an_explicit_seat_wins_over_occupancy() {
        let lobby = lobby_with(&[]);
        assert_eq!(
            assign_join(false, Some(2), Some(&lobby)).unwrap(),
            (Role::P2, Some(2))
        );
        assert!(assign_join(false, Some(0), None).is_err());
        assert!(assign_join(false, Some(3), None).is_err());
    }

    #[test]
    fn the_loser_steps_out_and_clears_its_slot() {
        let lobby = rotation(2, "watcher");
        let mut current = Some(2);
        let mut state = state_primed(Some(2));
        let (port, handle) = expect_toggle();
        reconcile_rotation(&mut state, &lobby, "player-two", &mut current, port);
        handle.join().unwrap();
        assert_eq!(current, None);
        assert_eq!(state.last, Some(3));
    }

    #[test]
    fn the_queue_head_steps_in_once_the_losing_seat_is_free() {
        let lobby = freed_rotation("watcher");
        let mut current = None;
        let mut state = state_primed(Some(2));
        let (port, handle) = expect_toggle();
        reconcile_rotation(&mut state, &lobby, "watcher", &mut current, port);
        handle.join().unwrap();
        assert_eq!(current, Some(2));
        assert_eq!(state.last, Some(3));
    }

    #[test]
    fn the_queue_head_waits_while_the_losing_seat_is_occupied() {
        let lobby = rotation(2, "watcher");
        let mut current = None;
        let mut state = state_primed(Some(2));
        let (server, port) = silent_port(Duration::from_millis(100));
        reconcile_rotation(&mut state, &lobby, "watcher", &mut current, port);
        let mut buffer = [0u8; 8];
        assert!(server.recv_from(&mut buffer).is_err());
        assert_eq!(current, None);
        assert_eq!(state.last, Some(2));
        assert!(state.waiting_logged);
    }

    #[test]
    fn the_queue_head_steps_in_after_the_loser_steps_out() {
        let mut current = None;
        let mut state = state_primed(Some(2));
        let (port, handle) = expect_toggle();
        reconcile_rotation(
            &mut state,
            &rotation(2, "watcher"),
            "watcher",
            &mut current,
            port,
        );
        assert_eq!(current, None);
        reconcile_rotation(
            &mut state,
            &freed_rotation("watcher"),
            "watcher",
            &mut current,
            port,
        );
        handle.join().unwrap();
        assert_eq!(current, Some(2));
        assert_eq!(state.last, Some(3));
        assert!(!state.waiting_logged);
    }

    #[test]
    fn the_awaiting_coin_names_the_seated_incoming_until_their_coin_lands() {
        let lobby = seated_rotation("watcher");
        assert_eq!(
            awaiting_coin(&lobby, &snapshot(0x01, 0x00)),
            Some("watcher".to_string())
        );
        assert_eq!(awaiting_coin(&lobby, &snapshot(0x01, 0x01)), None);
    }

    #[test]
    fn the_awaiting_coin_is_quiet_until_the_incoming_holds_the_seat() {
        let lobby = rotation(2, "watcher");
        assert_eq!(awaiting_coin(&lobby, &snapshot(0x01, 0x00)), None);
    }

    #[test]
    fn the_awaiting_coin_reads_p1s_byte_when_the_incoming_takes_seat_one() {
        let mut lobby = lobby_with(&[(1, "watcher"), (2, "player-one")]);
        lobby.set_rotation(Rotation {
            id: 3,
            loser_slot: 1,
            incoming: Some("watcher".into()),
        });
        assert_eq!(
            awaiting_coin(&lobby, &snapshot(0x00, 0x01)),
            Some("watcher".to_string())
        );
        assert_eq!(awaiting_coin(&lobby, &snapshot(0x01, 0x01)), None);
    }

    #[test]
    fn an_uninvolved_player_does_not_toggle() {
        let lobby = rotation(2, "watcher");
        let mut current = Some(1);
        let mut state = state_primed(Some(2));
        let (server, port) = silent_port(Duration::from_millis(50));
        reconcile_rotation(&mut state, &lobby, "player-one", &mut current, port);
        let mut buffer = [0u8; 8];
        assert!(server.recv_from(&mut buffer).is_err());
        assert_eq!(state.last, Some(3));
    }

    #[test]
    fn the_first_lobby_only_primes_the_rotation() {
        let lobby = rotation(2, "watcher");
        let mut current = Some(2);
        let mut state = RotationState::default();
        let (_server, port) = silent_port(Duration::from_millis(50));
        reconcile_rotation(&mut state, &lobby, "player-two", &mut current, port);
        assert_eq!(state.last, Some(3));
        assert!(state.primed);
        assert_eq!(current, Some(2));
    }

    #[test]
    fn the_queue_head_steps_in_from_the_relayed_lobby() {
        let mut host = rotation(2, "watcher");
        let mut seats = host.seats();
        seats.set(2, None);
        host.set_seats(&seats);
        let seen = relayed(&host);
        let (port, handle) = expect_toggle();
        let mut current = None;
        let mut state = state_primed(None);
        reconcile_rotation(&mut state, &seen, "watcher", &mut current, port);
        handle.join().unwrap();
        assert_eq!(current, Some(2));
        assert_eq!(state.last, Some(3));
    }

    #[test]
    fn a_repeated_rotation_id_is_acted_on_once() {
        let seen = relayed(&freed_rotation("watcher"));
        let (server, port) = silent_port(Duration::from_millis(100));
        let mut current = None;
        let mut state = state_primed(None);
        reconcile_rotation(&mut state, &seen, "watcher", &mut current, port);
        reconcile_rotation(&mut state, &seen, "watcher", &mut current, port);
        let mut buffer = [0u8; 64];
        let (len, _) = server.recv_from(&mut buffer).unwrap();
        assert_eq!(&buffer[..len], b"NETPLAY_GAME_WATCH\n");
        assert!(server.recv_from(&mut buffer).is_err());
    }
}
