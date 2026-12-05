use crate::constants;
use crate::lobby::Lobby;
use crate::mute::Mute;
use crate::netplay::NetplayTracker;
use crate::results::{self, RoundWatcher};
use crate::retroarch::{self, MatchRequest, RetroArch, Role};
use crate::rotation::{self, RotationState};
use crate::sets::{winner_slot, SetEvent, SetMachine};
use crate::settings::{HostSeat, Settings};
use crate::ui;
use cabinet_cartridge::protocol::{
    decode, encode, FromProgram, Level, Line, Member, Role as CabinetRole, SessionStart, ToProgram,
    Widget,
};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

pub(crate) enum Event {
    Cabinet(ToProgram),
    CabinetClosed,
    Emulator(String),
}

pub(crate) struct Out<W>(pub W);

impl<W: Write> Out<W> {
    pub fn say(&mut self, message: &FromProgram) {
        let _ = writeln!(self.0, "{}", encode(message));
        let _ = self.0.flush();
    }

    pub fn log(&mut self, level: Level, message: impl Into<String>) {
        self.say(&FromProgram::Log {
            level,
            message: message.into(),
        });
    }

    pub fn fail(&mut self, message: impl Into<String>) {
        self.say(&FromProgram::Error {
            message: message.into(),
            fatal: true,
        });
    }
}

/// A RetroArch nickname for every member: its display name, sanitized and cut to fit RetroArch's
/// 32-byte limit, with a short id suffix when two members share a name (two instances on one
/// machine, or two friends with the same name).
pub(crate) fn nicknames(members: &[Member]) -> BTreeMap<String, String> {
    let base = |name: &str| {
        let clean: String = retroarch::sanitize_value(name)
            .chars()
            .filter(|c| !c.is_control())
            .collect();
        let clean = clean.trim();
        let clean = if clean.is_empty() { "player" } else { clean };
        clean.chars().take(20).collect::<String>()
    };
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for member in members {
        *counts.entry(base(&member.name)).or_default() += 1;
    }
    members
        .iter()
        .map(|member| {
            let name = base(&member.name);
            let nick = if counts[&name] > 1 {
                let tail: String = member
                    .id
                    .chars()
                    .rev()
                    .filter(|c| c.is_ascii_alphanumeric())
                    .take(4)
                    .collect::<Vec<_>>()
                    .into_iter()
                    .rev()
                    .collect();
                format!("{name}-{tail}")
            } else {
                name
            };
            (member.id.clone(), nick)
        })
        .collect()
}

fn free_udp_port() -> crate::util::Result<u16> {
    let socket = std::net::UdpSocket::bind((std::net::Ipv4Addr::LOCALHOST, 0))?;
    Ok(socket.local_addr()?.port())
}

fn safe_dir_name(id: &str) -> String {
    id.chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect()
}

/// The core RetroArch loads must be named `fbneo_libretro.<ext>`: RetroArch resolves a core's
/// netplay support by its file name. The downloaded asset has the Cabinet's own name, so copy it.
fn stage_core(asset: &Path, data: &Path) -> crate::util::Result<PathBuf> {
    let dir = data.join("core");
    std::fs::create_dir_all(&dir)
        .map_err(|err| format!("cannot create {}: {err}", dir.display()))?;
    let dest = dir.join(retroarch::core::core_file_name());
    let same = match (std::fs::metadata(asset), std::fs::metadata(&dest)) {
        (Ok(source), Ok(staged)) => source.len() == staged.len(),
        (Err(err), _) => {
            return Err(format!("the FBNeo core is missing ({}): {err}", asset.display()).into())
        }
        _ => false,
    };
    if !same {
        std::fs::copy(asset, &dest).map_err(|err| format!("cannot stage the FBNeo core: {err}"))?;
    }
    Ok(dest)
}

const PLACED: &str = "placed-core.txt";

/// Remove the core files an earlier session of this member placed in RetroArch's cores folder.
pub(crate) fn remove_placed(instance: &Path) {
    let record = instance.join(PLACED);
    let Ok(text) = std::fs::read_to_string(&record) else {
        return;
    };
    for line in text.lines().filter(|line| !line.trim().is_empty()) {
        match std::fs::remove_file(line) {
            Ok(()) => log::info!("removed {line}"),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => log::warn!("cannot remove {line}: {err}"),
        }
    }
    let _ = std::fs::remove_file(record);
}

fn record_placed(instance: &Path, placed: &[PathBuf]) {
    if placed.is_empty() {
        return;
    }
    let text: String = placed
        .iter()
        .map(|path| format!("{}\n", path.display()))
        .collect();
    if let Err(err) = std::fs::write(instance.join(PLACED), text) {
        log::warn!("cannot record the placed core: {err}");
    }
}

struct Emulator {
    child: Child,
    role: Role,
}

struct Prepared {
    settings: Settings,
    nicks: BTreeMap<String, String>,
    own_nick: String,
    instance: PathBuf,
    retroarch: RetroArch,
}

impl Prepared {
    fn new(start: &SessionStart, core: &Path) -> crate::util::Result<Self> {
        let settings = Settings::parse(&start.settings)?;
        let data = PathBuf::from(&start.paths.data);
        let instance = data.join("instances").join(safe_dir_name(&start.me.id));
        std::fs::create_dir_all(&instance)
            .map_err(|err| format!("cannot create {}: {err}", instance.display()))?;
        remove_placed(&instance);
        let core = stage_core(core, &data)?;
        let mut options = settings.options.clone();
        options.command_port = free_udp_port()?;
        let retroarch = RetroArch::new(&options, core, instance.join("retroarch"));
        retroarch.check_installed()?;
        let nicks = nicknames(&start.members);
        let own_nick = nicks
            .get(&start.me.id)
            .cloned()
            .unwrap_or_else(|| retroarch::sanitize_value(&start.me.name));
        Ok(Self {
            settings,
            nicks,
            own_nick,
            instance,
            retroarch,
        })
    }
}

pub(crate) struct Session<W: Write> {
    out: Out<W>,
    start: SessionStart,
    settings: Settings,
    nicks: BTreeMap<String, String>,
    own_nick: String,
    instance: PathBuf,
    retroarch: RetroArch,
    emulator: Option<Emulator>,
    tracker: NetplayTracker,
    current_slot: Option<u8>,
    mute: Mute,
    lobby: Option<Lobby>,
    watcher: RoundWatcher,
    machine: SetMachine,
    rotation: RotationState,
    member_nicks: BTreeMap<String, String>,
    waiting_since: Instant,
    join_attempts: u8,
    join_failed: bool,
    retry_at: Option<Instant>,
    status: String,
    published: Option<(Value, Vec<Widget>)>,
    ticks: u64,
}

impl<W: Write> Session<W> {
    pub(crate) fn new(
        start: SessionStart,
        core: &Path,
        out: Out<W>,
    ) -> Result<Self, (crate::util::Error, Out<W>)> {
        match Prepared::new(&start, core) {
            Ok(prepared) => Ok(Self::assemble(start, prepared, out)),
            Err(err) => Err((err, out)),
        }
    }

    fn assemble(start: SessionStart, prepared: Prepared, out: Out<W>) -> Self {
        let Prepared {
            settings,
            nicks,
            own_nick,
            instance,
            retroarch,
        } = prepared;
        let first_to = settings.first_to;
        let mute = Mute::new(
            settings.options.mute_spectators,
            settings.options.keep_muted,
        );
        let host_seat = match settings.host_seat {
            HostSeat::Player(seat) => Some(seat),
            HostSeat::Spectate => None,
        };
        let lobby = (start.role == CabinetRole::Host)
            .then(|| Lobby::new(own_nick.clone(), first_to, host_seat));
        let tracker = if start.role == CabinetRole::Host {
            NetplayTracker::hosted_by(&own_nick)
        } else {
            NetplayTracker::new()
        };
        Self {
            out,
            settings,
            nicks,
            own_nick,
            instance,
            retroarch,
            emulator: None,
            tracker,
            current_slot: None,
            mute,
            lobby,
            watcher: RoundWatcher::new(),
            machine: SetMachine::new(first_to),
            rotation: RotationState::default(),
            member_nicks: BTreeMap::new(),
            waiting_since: Instant::now(),
            join_attempts: 0,
            join_failed: false,
            retry_at: None,
            status: "Starting RetroArch".to_string(),
            published: None,
            ticks: 0,
            start,
        }
    }

    fn is_host(&self) -> bool {
        self.start.role == CabinetRole::Host
    }

    fn host_address(&self) -> Option<String> {
        self.start
            .members
            .iter()
            .find(|member| member.id == self.start.host)
            .map(|member| member.address.clone())
    }

    fn launch(&mut self, role: Role, seat: Option<u8>, spectate: bool) -> crate::util::Result<()> {
        if let Some(core_dir) = self.retroarch.core_dir().map(Path::to_path_buf) {
            match retroarch::core::ensure_core_visible(self.retroarch.core(), &core_dir) {
                Ok(placed) => record_placed(&self.instance, &placed),
                Err(err) => log::warn!("{err}"),
            }
        }
        let peer = if role == Role::P1 {
            String::new()
        } else {
            self.host_address()
                .ok_or("the room's host is not in the member list")?
        };
        let rom = self.settings.rom.clone();
        let spec = self.retroarch.spec(&MatchRequest {
            role,
            player_slot: seat,
            rom_path: &rom,
            peer_ip: &peer,
            start_as_spectator: spectate,
            nickname: &self.own_nick,
        })?;
        log::info!(
            "launching RetroArch as {} (seat {seat:?}, command port {})",
            role.key(),
            self.retroarch.command_port()
        );
        let child = crate::util::command(&spec.program)
            .args(&spec.args)
            .current_dir(&spec.cwd)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|err| format!("cannot start RetroArch ({}): {err}", spec.program.display()))?;
        self.emulator = Some(Emulator { child, role });
        if role != Role::P1 {
            self.join_attempts += 1;
        }
        self.current_slot = if spectate { None } else { seat };
        self.mute.launched(role == Role::Spectator);
        self.status = match (role, seat, spectate) {
            (Role::P1, _, true) => "Hosting as a spectator".to_string(),
            (Role::P1, Some(seat), _) => format!("Hosting as player {seat}"),
            (Role::Spectator, _, _) => "Watching — you're in the queue".to_string(),
            (_, Some(seat), _) => format!("Joining as player {seat}"),
            _ => "Joining".to_string(),
        };
        Ok(())
    }

    fn pipe_output(&mut self, events: &Sender<Event>) {
        let Some(emulator) = self.emulator.as_mut() else {
            return;
        };
        let streams: Vec<Box<dyn std::io::Read + Send>> = [
            emulator
                .child
                .stdout
                .take()
                .map(|s| Box::new(s) as Box<dyn std::io::Read + Send>),
            emulator
                .child
                .stderr
                .take()
                .map(|s| Box::new(s) as Box<dyn std::io::Read + Send>),
        ]
        .into_iter()
        .flatten()
        .collect();
        for stream in streams {
            let events = events.clone();
            std::thread::spawn(move || {
                for line in std::io::BufReader::new(stream)
                    .lines()
                    .map_while(Result::ok)
                {
                    if events.send(Event::Emulator(line)).is_err() {
                        break;
                    }
                }
            });
        }
    }

    fn on_emulator_line(&mut self, line: &str) {
        let Some(role) = self.emulator.as_ref().map(|emulator| emulator.role) else {
            return;
        };
        if line.contains("[Netplay]") {
            log::info!("retroarch: {line}");
        } else {
            log::debug!("retroarch: {line}");
        }
        if role != Role::P1 && line.contains("Failed to connect to host") {
            self.join_failed = true;
        }
        if !self.tracker.feed(role, line) {
            return;
        }
        let info = self.tracker.info().clone();
        if role != Role::P1 {
            match info.self_player {
                Some(slot) if slot > 2 => self.step_out_of_extra_slot(slot),
                Some(slot) => {
                    self.current_slot = Some(slot);
                    self.follow_seat();
                }
                None => {}
            }
        }
        if let Some(lobby) = self
            .lobby
            .as_mut()
            .filter(|_| self.start.role == CabinetRole::Host)
        {
            lobby.observe_netplay(&info);
        }
    }

    /// Two joiners that read the same free seat both ask for it; RetroArch gives the second one
    /// the next input device ("player 3"), which the game never reads and the lobby cannot seat.
    /// Step back out to spectate, so the host queues this member for the next rotation instead.
    fn step_out_of_extra_slot(&mut self, slot: u8) {
        log::info!("joined as player {slot}, which the game does not use; spectating instead");
        match retroarch::command::toggle_game_watch(self.retroarch.command_port()) {
            Ok(()) => {
                self.current_slot = None;
                self.follow_seat();
            }
            Err(err) => log::warn!("cannot step out of player {slot}: {err}"),
        }
    }

    fn follow_seat(&mut self) {
        self.mute
            .follow_seat(self.current_slot, self.retroarch.command_port());
        self.status = seat_status(self.is_host(), self.current_slot);
    }

    fn on_member_state(&mut self, member_id: &str, state: &Value) {
        if let Some(nick) = state.get("nick").and_then(Value::as_str) {
            self.member_nicks
                .insert(nick.to_string(), member_id.to_string());
        }
        if !self.is_host() && member_id == self.start.host {
            if let Some(lobby) = Lobby::from_public(state) {
                self.lobby = Some(lobby);
            }
        }
    }

    fn host_tick(&mut self) {
        let port = self.retroarch.command_port();
        let mut nicks = self.member_nicks.clone();
        nicks.insert(self.own_nick.clone(), self.start.me.id.clone());
        let Some(lobby) = self.lobby.as_mut() else {
            return;
        };
        lobby.set_nicks(nicks);
        match results::read_snapshot(port, results::SFIII3NR1) {
            Ok(snapshot) => {
                if self.ticks.is_multiple_of(20) {
                    log::debug!("set runner snapshot #{}: {snapshot:?}", self.ticks);
                }
                if let Some(outcome) = self.watcher.observe(snapshot) {
                    log::info!("set runner outcome: {outcome:?}");
                    let event = self.machine.observe(outcome);
                    lobby.set_score(self.machine.score());
                    if let SetEvent::SetWon(winner) = event {
                        if let Some(slot) = winner_slot(winner) {
                            if let Some(rotation) = lobby.announce_rotation(slot) {
                                log::info!(
                                    "set won in slot {slot}; rotation {} -> {:?}",
                                    rotation.id,
                                    rotation.incoming
                                );
                            }
                        }
                    }
                }
                let awaiting = rotation::awaiting_coin(lobby, &snapshot);
                if awaiting != lobby.awaiting_coin {
                    log::info!("awaiting coin: {awaiting:?}");
                }
                lobby.set_awaiting_coin(awaiting);
            }
            Err(err) => log::debug!("set watcher read failed: {err}"),
        }
        let lobby = lobby.clone();
        let before = self.current_slot;
        rotation::reconcile_rotation(
            &mut self.rotation,
            &lobby,
            &self.own_nick,
            &mut self.current_slot,
            port,
        );
        if self.current_slot != before {
            self.follow_seat();
        }
    }

    fn member_tick(&mut self) -> crate::util::Result<()> {
        if self.join_failed {
            self.join_failed = false;
            if self.join_attempts >= constants::JOIN_ATTEMPTS {
                return Err(format!(
                    "cannot reach the host's game after {} tries",
                    self.join_attempts
                )
                .into());
            }
            log::warn!(
                "the host's game was not reachable (try {}); trying again",
                self.join_attempts
            );
            self.stop_emulator();
            self.tracker = NetplayTracker::new();
            self.current_slot = None;
            self.retry_at = Some(Instant::now() + constants::JOIN_RETRY_DELAY);
            self.status = "Waiting for the host's game to open".to_string();
            return Ok(());
        }
        if self.emulator.is_none() {
            if self.retry_at.is_some_and(|at| Instant::now() < at) {
                return Ok(());
            }
            let waited = self.waiting_since.elapsed() >= constants::HOST_STATE_WAIT;
            if self.lobby.is_none() && !waited {
                self.status = "Waiting for the host".to_string();
                return Ok(());
            }
            if self.lobby.is_none() {
                log::warn!("no lobby from the host yet; joining on the default seat");
            }
            let (role, seat) = rotation::assign_join(false, None, self.lobby.as_ref())?;
            self.launch(role, seat, role == Role::Spectator)?;
            return Ok(());
        }
        if let Some(lobby) = self.lobby.clone() {
            let before = self.current_slot;
            rotation::reconcile_rotation(
                &mut self.rotation,
                &lobby,
                &self.own_nick,
                &mut self.current_slot,
                self.retroarch.command_port(),
            );
            if self.current_slot != before {
                self.follow_seat();
            }
        }
        Ok(())
    }

    fn public(&self) -> Value {
        let mut public = match self.lobby.as_ref().filter(|_| self.is_host()) {
            Some(lobby) => lobby.to_public(),
            None => json!({}),
        };
        public["nick"] = json!(self.own_nick);
        public["seat"] = json!(self.current_slot);
        public
    }

    fn widgets(&self) -> Vec<Widget> {
        let mut names: BTreeMap<String, String> = BTreeMap::new();
        let mut ids: BTreeMap<String, String> = self.member_nicks.clone();
        if let Some(lobby) = &self.lobby {
            ids.extend(lobby.nicks.clone());
        }
        for (id, nick) in &self.nicks {
            ids.entry(nick.clone()).or_insert_with(|| id.clone());
        }
        for member in &self.start.members {
            names.insert(member.id.clone(), member.name.clone());
        }
        ui::render(&ui::View {
            status: &self.status,
            lobby: self.lobby.as_ref(),
            own_nick: &self.own_nick,
            own_id: &self.start.me.id,
            ids: &ids,
            names: &names,
        })
    }

    fn publish(&mut self) {
        let next = (self.public(), self.widgets());
        if self.published.as_ref() == Some(&next) {
            return;
        }
        self.out.say(&FromProgram::State {
            public: next.0.clone(),
            ui: next.1.clone(),
        });
        self.published = Some(next);
    }

    /// The emulator's exit: `Some(message)` when it ended by itself.
    fn emulator_exit(&mut self) -> Option<String> {
        let emulator = self.emulator.as_mut()?;
        match emulator.child.try_wait() {
            Ok(Some(status)) if status.success() => Some(String::new()),
            Ok(Some(status)) => Some(format!("RetroArch exited ({status})")),
            Ok(None) => None,
            Err(err) => Some(format!("cannot watch RetroArch: {err}")),
        }
    }

    fn stop_emulator(&mut self) {
        let Some(mut emulator) = self.emulator.take() else {
            return;
        };
        let _ = retroarch::command::send(self.retroarch.command_port(), "QUIT");
        let deadline = Instant::now() + constants::STOP_GRACE;
        while Instant::now() < deadline {
            if let Ok(Some(_)) = emulator.child.try_wait() {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        if let Ok(None) = emulator.child.try_wait() {
            let _ = emulator.child.kill();
        }
        let _ = emulator.child.wait();
    }

    fn finish(&mut self) {
        self.stop_emulator();
        remove_placed(&self.instance);
    }

    pub(crate) fn run(mut self, events: Sender<Event>, inbox: Receiver<Event>) -> i32 {
        if self.is_host() {
            let (seat, spectate) = match self.settings.host_seat {
                HostSeat::Player(seat) => (Some(seat), false),
                HostSeat::Spectate => (None, true),
            };
            if let Err(err) = self.launch(Role::P1, seat, spectate) {
                self.out.fail(err.to_string());
                self.finish();
                return 2;
            }
            self.pipe_output(&events);
            self.out.say(&FromProgram::Ready {});
        }
        self.publish();
        let mut next_tick = Instant::now() + constants::SET_POLL;
        loop {
            let wait = next_tick.saturating_duration_since(Instant::now());
            match inbox.recv_timeout(wait) {
                Ok(Event::Cabinet(ToProgram::Stop {})) | Ok(Event::CabinetClosed) => {
                    self.finish();
                    return 0;
                }
                Ok(Event::Cabinet(ToProgram::MemberState { member_id, state })) => {
                    self.on_member_state(&member_id, &state);
                }
                Ok(Event::Cabinet(ToProgram::RoomChanged { members })) => {
                    self.nicks = nicknames(&members);
                    self.start.members = members;
                }
                Ok(Event::Cabinet(ToProgram::JoinRequest { member })) => {
                    self.out.say(&FromProgram::JoinAnswer {
                        member_id: member.id,
                        allow: true,
                        reason: None,
                    });
                }
                Ok(Event::Cabinet(_)) => {}
                Ok(Event::Emulator(line)) => self.on_emulator_line(&line),
                Err(RecvTimeoutError::Timeout) => {
                    next_tick = Instant::now() + constants::SET_POLL;
                    self.ticks += 1;
                    if let Some(message) = self.emulator_exit() {
                        self.emulator = None;
                        remove_placed(&self.instance);
                        if message.is_empty() {
                            self.out.log(Level::Info, "RetroArch closed");
                            return 0;
                        }
                        self.out.fail(message);
                        return 5;
                    }
                    if self.is_host() {
                        self.host_tick();
                    } else {
                        let launched = self.emulator.is_some();
                        if let Err(err) = self.member_tick() {
                            self.out.fail(err.to_string());
                            self.finish();
                            return 2;
                        }
                        if !launched && self.emulator.is_some() {
                            self.pipe_output(&events);
                            if self.join_attempts == 1 {
                                self.out.say(&FromProgram::Ready {});
                            }
                        }
                    }
                }
                Err(RecvTimeoutError::Disconnected) => {
                    self.finish();
                    return 0;
                }
            }
            self.publish();
        }
    }
}

/// The status line once a session is under way: where this member sits now.
fn seat_status(is_host: bool, slot: Option<u8>) -> String {
    match (is_host, slot) {
        (true, Some(slot)) => format!("Hosting as player {slot}"),
        (false, Some(slot)) => format!("Playing as player {slot}"),
        (_, None) => "Watching — you're in the queue".to_string(),
    }
}

/// Read the Cabinet's events on a thread, so the session loop can also wait on RetroArch's
/// output and its own tick.
pub(crate) fn spawn_reader(
    lines: impl Iterator<Item = String> + Send + 'static,
    events: Sender<Event>,
) {
    std::thread::spawn(move || {
        for line in lines {
            if let Line::Message(message) = decode::<ToProgram>(&line) {
                if events.send(Event::Cabinet(message)).is_err() {
                    return;
                }
            }
        }
        let _ = events.send(Event::CabinetClosed);
    });
}

pub(crate) fn run(core: &Path, input: impl BufRead + Send + 'static, output: impl Write) -> i32 {
    let mut out = Out(output);
    let mut lines = input.lines().map_while(Result::ok);
    let start = match lines.next().map(|line| decode::<ToProgram>(&line)) {
        Some(Line::Message(ToProgram::SessionStart(start))) => start,
        None => return 10,
        Some(_) => {
            out.fail("the first message was not session.start");
            return 11;
        }
    };
    let session = match Session::new(start, core, out) {
        Ok(session) => session,
        Err((err, mut out)) => {
            log::error!("{err}");
            out.fail(err.to_string());
            return 2;
        }
    };
    let (events, inbox) = mpsc::channel();
    spawn_reader(lines, events.clone());
    session.run(events, inbox)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn member(id: &str, name: &str) -> Member {
        Member {
            id: id.to_string(),
            name: name.to_string(),
            address: "127.0.0.1".to_string(),
        }
    }

    #[test]
    fn the_status_follows_the_seat() {
        assert_eq!(seat_status(true, Some(1)), "Hosting as player 1");
        assert_eq!(seat_status(false, Some(2)), "Playing as player 2");
        assert_eq!(seat_status(true, None), "Watching — you're in the queue");
        assert_eq!(seat_status(false, None), "Watching — you're in the queue");
    }

    #[test]
    fn nicknames_are_the_names_when_they_are_unique() {
        let nicks = nicknames(&[member("n1", "player-one"), member("n2", "friend")]);
        assert_eq!(nicks["n1"], "player-one");
        assert_eq!(nicks["n2"], "friend");
    }

    #[test]
    fn shared_names_get_an_id_suffix() {
        let nicks = nicknames(&[
            member("nAAAA1111", "player-one"),
            member("nBBBB2222", "player-one"),
        ]);
        assert_eq!(nicks["nAAAA1111"], "player-one-1111");
        assert_eq!(nicks["nBBBB2222"], "player-one-2222");
    }

    #[test]
    fn nicknames_are_cleaned_and_never_empty() {
        let nicks = nicknames(&[member("n1", "  \"quoted\"\n"), member("n2", "")]);
        assert_eq!(nicks["n1"], "quoted");
        assert_eq!(nicks["n2"], "player");
    }

    #[test]
    fn the_staged_core_has_the_name_retroarch_expects() {
        let dir = std::env::temp_dir().join(format!("sf3-stage-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let asset = dir.join("fbneo-core");
        std::fs::write(&asset, b"core").unwrap();
        let staged = stage_core(&asset, &dir).unwrap();
        assert_eq!(
            staged.file_name().unwrap(),
            retroarch::core::core_file_name()
        );
        assert_eq!(std::fs::read(&staged).unwrap(), b"core");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn placed_files_are_removed_and_forgotten() {
        let dir = std::env::temp_dir().join(format!("sf3-placed-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let placed = dir.join("fbneo_libretro.so");
        std::fs::write(&placed, b"core").unwrap();
        record_placed(&dir, std::slice::from_ref(&placed));
        remove_placed(&dir);
        assert!(!placed.exists());
        assert!(!dir.join(PLACED).exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
