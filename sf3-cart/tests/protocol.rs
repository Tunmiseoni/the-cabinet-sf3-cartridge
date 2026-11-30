#![cfg(unix)]

use cabinet_cartridge::protocol::{
    decode, encode, FromProgram, Line, Me, Member, Paths, Role, SessionStart, ToProgram, Widget,
};
use cabinet_cartridge::Platform;
use serde_json::{json, Map, Value};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

struct Scratch(PathBuf);

impl Scratch {
    fn new(tag: &str) -> Self {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir =
            std::env::temp_dir().join(format!("sf3-protocol-{tag}-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(dir.join("roms")).unwrap();
        std::fs::create_dir_all(dir.join("home")).unwrap();
        std::fs::create_dir_all(dir.join("data")).unwrap();
        std::fs::write(dir.join("roms/sfiii3nr1.zip"), b"rom").unwrap();
        std::fs::write(dir.join("fbneo-core"), b"core").unwrap();
        Self(dir)
    }

    fn fake_retroarch(&self, lines: &[&str]) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let mut script = format!(
            "#!/bin/sh\nprintf '%s\\n' \"$@\" > '{}'\n",
            self.0.join("args.txt").display()
        );
        for line in lines {
            script.push_str(&format!("echo '{line}'\n"));
        }
        script.push_str("exec sleep 60\n");
        let path = self.0.join("retroarch");
        std::fs::write(&path, script).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    fn args(&self) -> Vec<String> {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let text = std::fs::read_to_string(self.0.join("args.txt")).unwrap_or_default();
            if text.contains("--nick") || Instant::now() >= deadline {
                return text.lines().map(str::to_string).collect();
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    fn placed_cores(&self) -> Vec<PathBuf> {
        fn walk(dir: &Path, found: &mut Vec<PathBuf>) {
            for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    walk(&path, found);
                } else if path
                    .file_name()
                    .is_some_and(|name| name.to_string_lossy().starts_with("fbneo_libretro"))
                {
                    found.push(path);
                }
            }
        }
        let mut found = Vec::new();
        walk(&self.0.join("home"), &mut found);
        found
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn member(id: &str, name: &str) -> Member {
    Member {
        id: id.to_string(),
        name: name.to_string(),
        address: "127.0.0.1".to_string(),
    }
}

fn start(scratch: &Scratch, role: Role, me: &str, retroarch: &Path) -> SessionStart {
    let members = vec![
        member("n1", "player-one"),
        member("n2", "friend"),
        member("n3", "watcher"),
    ];
    let name = members
        .iter()
        .find(|member| member.id == me)
        .unwrap()
        .name
        .clone();
    SessionStart {
        role,
        me: Me {
            id: me.to_string(),
            name,
        },
        host: "n1".to_string(),
        members,
        service: None,
        settings: Map::from_iter([
            (
                "rom_dir".to_string(),
                json!(scratch.0.join("roms").display().to_string()),
            ),
            (
                "retroarch".to_string(),
                json!(retroarch.display().to_string()),
            ),
        ]),
        paths: Paths {
            cartridge: scratch.0.display().to_string(),
            data: scratch.0.join("data").display().to_string(),
        },
        platform: Platform::current().unwrap(),
    }
}

struct Program {
    child: Child,
    stdin: ChildStdin,
    lines: Receiver<String>,
}

impl Program {
    fn start(scratch: &Scratch, start: &SessionStart) -> Self {
        let home = scratch.0.join("home");
        let mut child = Command::new(env!("CARGO_BIN_EXE_sf3-cart"))
            .arg("--core")
            .arg(scratch.0.join("fbneo-core"))
            .env("HOME", &home)
            .env("XDG_CONFIG_HOME", home.join(".config"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let stdout = child.stdout.take().unwrap();
        let (tx, lines) = mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
        let mut program = Self {
            stdin: child.stdin.take().unwrap(),
            child,
            lines,
        };
        program.send(&ToProgram::SessionStart(start.clone()));
        program
    }

    fn send(&mut self, message: &ToProgram) {
        writeln!(self.stdin, "{}", encode(message)).unwrap();
        self.stdin.flush().unwrap();
    }

    fn wait_for(&self, what: &str, test: impl Fn(&FromProgram) -> bool) -> FromProgram {
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let line = self
                .lines
                .recv_timeout(left)
                .unwrap_or_else(|_| panic!("timed out waiting for {what}"));
            if let Line::Message(message) = decode::<FromProgram>(&line) {
                if test(&message) {
                    return message;
                }
            }
        }
    }

    fn wait_for_public(&self, what: &str, test: impl Fn(&Value) -> bool) -> (Value, Vec<Widget>) {
        match self.wait_for(what, |message| match message {
            FromProgram::State { public, .. } => test(public),
            _ => false,
        }) {
            FromProgram::State { public, ui } => (public, ui),
            _ => unreachable!(),
        }
    }

    fn stop(mut self) -> i32 {
        self.send(&ToProgram::Stop {});
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                return status.code().unwrap_or(-1);
            }
            assert!(Instant::now() < deadline, "sf3-cart did not stop");
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

#[test]
fn the_host_runs_the_lobby_from_its_netplay_log() {
    let scratch = Scratch::new("host");
    let retroarch = scratch.fake_retroarch(&[
        "[INFO] [Netplay] You have joined as player 1",
        "[INFO] [Netplay] Got connection from: \"friend\"",
        "[INFO] [Netplay] friend has joined as player 2 (ping: 10 ms)",
        "[INFO] [Netplay] Got connection from: \"watcher\"",
    ]);
    let mut program = Program::start(&scratch, &start(&scratch, Role::Host, "n1", &retroarch));
    program.wait_for("ready", |message| matches!(message, FromProgram::Ready {}));
    let (public, _) = program.wait_for_public("the seats and the queue", |public| {
        public["lobby"]["seats"] == json!(["player-one", "friend"])
            && public["lobby"]["queue"] == json!(["watcher"])
    });
    assert_eq!(public["nick"], json!("player-one"));
    assert_eq!(public["lobby"]["firstTo"], json!(2));

    program.send(&ToProgram::MemberState {
        member_id: "n3".to_string(),
        state: json!({"nick": "watcher", "seat": null}),
    });
    let (_, ui) = program.wait_for_public("the member's nickname", |public| {
        public["lobby"]["nicks"]["watcher"] == json!("n3")
    });
    assert!(ui.iter().any(|widget| matches!(
        widget,
        Widget::Queue { names } if names == &vec!["watcher".to_string()]
    )));

    let args = scratch.args();
    assert!(args.contains(&"-H".to_string()), "{args:?}");
    assert!(args.windows(2).any(|pair| pair == ["--nick", "player-one"]));
    assert!(
        !scratch.placed_cores().is_empty(),
        "the core was not placed"
    );
    assert_eq!(program.stop(), 0);
    assert!(
        scratch.placed_cores().is_empty(),
        "the placed core was left behind: {:?}",
        scratch.placed_cores()
    );
}

#[test]
fn a_member_joins_on_the_seat_the_hosts_lobby_leaves_free() {
    let scratch = Scratch::new("member");
    let retroarch = scratch.fake_retroarch(&["[INFO] [Netplay] You have joined as player 2"]);
    let mut program = Program::start(&scratch, &start(&scratch, Role::Member, "n2", &retroarch));
    program.wait_for_public("the waiting state", |public| {
        public["nick"] == json!("friend")
    });
    program.send(&ToProgram::MemberState {
        member_id: "n1".to_string(),
        state: json!({
            "nick": "player-one",
            "lobby": {
                "hostNick": "player-one",
                "firstTo": 2,
                "phase": "waiting",
                "players": 1,
                "spectators": 0,
                "hostSeat": 1,
                "seats": ["player-one", null],
                "queue": [],
                "revision": 1
            }
        }),
    });
    program.wait_for("ready", |message| matches!(message, FromProgram::Ready {}));
    let (_, ui) = program.wait_for_public("its seat", |public| public["seat"] == json!(2));
    assert!(ui
        .iter()
        .any(|widget| matches!(widget, Widget::Seats { .. })));
    let args = scratch.args();
    assert!(
        args.windows(2).any(|pair| pair == ["-C", "127.0.0.1"]),
        "{args:?}"
    );
    assert!(args.windows(2).any(|pair| pair == ["--nick", "friend"]));
    assert_eq!(program.stop(), 0);
}

#[test]
fn a_missing_rom_is_reported_to_the_cabinet() {
    let scratch = Scratch::new("no-rom");
    std::fs::remove_file(scratch.0.join("roms/sfiii3nr1.zip")).unwrap();
    let retroarch = scratch.fake_retroarch(&[]);
    let program = Program::start(&scratch, &start(&scratch, Role::Host, "n1", &retroarch));
    match program.wait_for("an error", |message| {
        matches!(message, FromProgram::Error { .. })
    }) {
        FromProgram::Error { message, fatal } => {
            assert!(fatal);
            assert!(message.contains("ROM not found"), "{message}");
        }
        _ => unreachable!(),
    }
}

#[test]
fn a_member_given_player_three_steps_out_to_spectate() {
    let scratch = Scratch::new("player-three");
    let retroarch = scratch.fake_retroarch(&[
        "[INFO] [Netplay] Connected to: \"player-one\"",
        "[INFO] [Netplay] You have joined as player 3 (ping: 18 ms)",
    ]);
    let mut program = Program::start(&scratch, &start(&scratch, Role::Member, "n3", &retroarch));
    program.send(&ToProgram::MemberState {
        member_id: "n1".to_string(),
        state: json!({
            "nick": "player-one",
            "lobby": {
                "hostNick": "player-one",
                "firstTo": 2,
                "phase": "waiting",
                "players": 1,
                "spectators": 0,
                "hostSeat": 1,
                "seats": ["player-one", null],
                "queue": [],
                "revision": 1
            }
        }),
    });
    program.wait_for("ready", |message| matches!(message, FromProgram::Ready {}));
    let (_, ui) = program.wait_for_public("spectating", |public| {
        public["seat"].is_null() && public["nick"] == json!("watcher")
    });
    assert!(ui.contains(&Widget::Text {
        value: "Watching — you're in the queue".to_string()
    }));
    assert_eq!(program.stop(), 0);
}
