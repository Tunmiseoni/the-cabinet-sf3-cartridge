use crate::lobby::Lobby;
use cabinet_cartridge::protocol::{Slot, Widget};
use std::collections::BTreeMap;

pub(crate) struct View<'a> {
    pub status: &'a str,
    pub lobby: Option<&'a Lobby>,
    pub own_nick: &'a str,
    pub own_id: &'a str,
    /// Netplay nickname -> member id.
    pub ids: &'a BTreeMap<String, String>,
    /// Member id -> display name.
    pub names: &'a BTreeMap<String, String>,
}

impl View<'_> {
    fn name(&self, nick: &str) -> String {
        self.ids
            .get(nick)
            .and_then(|id| self.names.get(id))
            .cloned()
            .unwrap_or_else(|| nick.to_string())
    }
}

pub(crate) const COIN_PROMPT: &str = "You're up — press start (num1)";

pub(crate) fn render(view: &View) -> Vec<Widget> {
    let mut widgets = vec![Widget::Text {
        value: view.status.to_string(),
    }];
    let Some(lobby) = view.lobby else {
        return widgets;
    };
    widgets.push(Widget::Seats {
        slots: lobby
            .seats
            .iter()
            .enumerate()
            .map(|(index, nick)| Slot {
                label: format!("P{}", index + 1),
                occupant: nick.as_deref().map(|nick| view.name(nick)),
            })
            .collect(),
    });
    let set = lobby.set;
    let rounds = if set.p1_rounds + set.p2_rounds > 0 {
        format!(" · rounds {}–{}", set.p1_rounds, set.p2_rounds)
    } else {
        String::new()
    };
    widgets.push(Widget::Score {
        left: i64::from(set.p1_games),
        right: i64::from(set.p2_games),
        label: Some(format!("First to {}{rounds}", lobby.first_to)),
    });
    widgets.push(Widget::Queue {
        names: lobby.queue.iter().map(|nick| view.name(nick)).collect(),
    });
    match lobby.awaiting_coin.as_deref() {
        Some(nick) if nick == view.own_nick => widgets.push(Widget::Prompt {
            text: COIN_PROMPT.to_string(),
            target: Some(view.own_id.to_string()),
        }),
        Some(nick) => widgets.push(Widget::Prompt {
            text: format!("Waiting for {} to coin in", view.name(nick)),
            target: None,
        }),
        None => {
            if let Some(rotation) = &lobby.rotation {
                let incoming = rotation.incoming.as_deref().unwrap_or_default();
                let seated = lobby
                    .seats
                    .get(usize::from(rotation.loser_slot.saturating_sub(1)))
                    .and_then(|seat| seat.as_deref())
                    == Some(incoming);
                if !seated && !incoming.is_empty() {
                    widgets.push(Widget::Text {
                        value: format!(
                            "{} steps in for P{}",
                            view.name(incoming),
                            rotation.loser_slot
                        ),
                    });
                }
            }
        }
    }
    widgets
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sets::{Rotation, Seats, SetScore};

    fn maps() -> (BTreeMap<String, String>, BTreeMap<String, String>) {
        let ids = BTreeMap::from([
            ("p-one".to_string(), "n1".to_string()),
            ("p-two".to_string(), "n2".to_string()),
            ("p-three".to_string(), "n3".to_string()),
        ]);
        let names = BTreeMap::from([
            ("n1".to_string(), "Player One".to_string()),
            ("n2".to_string(), "Player Two".to_string()),
            ("n3".to_string(), "Player Three".to_string()),
        ]);
        (ids, names)
    }

    fn lobby() -> Lobby {
        let mut lobby = Lobby::new("p-one", 2, Some(1));
        let mut seats = Seats::default();
        seats.set(1, Some("p-one".into()));
        seats.set(2, Some("p-two".into()));
        seats.enqueue("p-three".into());
        lobby.set_seats(&seats);
        lobby.set_score(SetScore {
            p1_games: 1,
            p2_games: 0,
            p1_rounds: 1,
            p2_rounds: 0,
        });
        lobby
    }

    fn view<'a>(
        lobby: &'a Lobby,
        own_nick: &'a str,
        own_id: &'a str,
        maps: &'a (BTreeMap<String, String>, BTreeMap<String, String>),
    ) -> View<'a> {
        View {
            status: "Hosting as player 1",
            lobby: Some(lobby),
            own_nick,
            own_id,
            ids: &maps.0,
            names: &maps.1,
        }
    }

    #[test]
    fn seats_score_and_queue_use_display_names() {
        let lobby = lobby();
        let maps = maps();
        let widgets = render(&view(&lobby, "p-one", "n1", &maps));
        assert!(widgets.contains(&Widget::Seats {
            slots: vec![
                Slot {
                    label: "P1".into(),
                    occupant: Some("Player One".into())
                },
                Slot {
                    label: "P2".into(),
                    occupant: Some("Player Two".into())
                },
            ]
        }));
        assert!(widgets.contains(&Widget::Score {
            left: 1,
            right: 0,
            label: Some("First to 2 · rounds 1–0".into())
        }));
        assert!(widgets.contains(&Widget::Queue {
            names: vec!["Player Three".into()]
        }));
    }

    #[test]
    fn the_incoming_player_is_prompted_and_the_others_see_who_they_wait_for() {
        let mut lobby = lobby();
        let mut seats = lobby.seats();
        seats.set(2, Some("p-three".into()));
        lobby.set_seats(&seats);
        lobby.set_rotation(Rotation {
            id: 4,
            loser_slot: 2,
            incoming: Some("p-three".into()),
        });
        lobby.set_awaiting_coin(Some("p-three".into()));
        let maps = maps();
        let theirs = render(&view(&lobby, "p-three", "n3", &maps));
        assert!(theirs.contains(&Widget::Prompt {
            text: COIN_PROMPT.into(),
            target: Some("n3".into())
        }));
        let mine = render(&view(&lobby, "p-one", "n1", &maps));
        assert!(mine.contains(&Widget::Prompt {
            text: "Waiting for Player Three to coin in".into(),
            target: None
        }));
        assert!(!mine.contains(&Widget::Prompt {
            text: COIN_PROMPT.into(),
            target: Some("n1".into())
        }));
    }

    #[test]
    fn a_pending_handover_is_shown() {
        let mut lobby = lobby();
        lobby.set_rotation(Rotation {
            id: 4,
            loser_slot: 2,
            incoming: Some("p-three".into()),
        });
        let maps = maps();
        let widgets = render(&view(&lobby, "p-one", "n1", &maps));
        assert!(widgets.contains(&Widget::Text {
            value: "Player Three steps in for P2".into()
        }));
    }

    #[test]
    fn without_a_lobby_only_the_status_shows() {
        let maps = maps();
        let widgets = render(&View {
            status: "Waiting for the host",
            lobby: None,
            own_nick: "p-two",
            own_id: "n2",
            ids: &maps.0,
            names: &maps.1,
        });
        assert_eq!(
            widgets,
            vec![Widget::Text {
                value: "Waiting for the host".into()
            }]
        );
    }
}
