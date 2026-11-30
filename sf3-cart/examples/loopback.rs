//! Plays The Cabinet's part for a room on one machine: starts a host and members of the SF3
//! cartridge's program over loopback, relays each one's `state.public` to the others as
//! `member.state`, and prints every change to their screens. Press Enter to stop them all.
//!
//! cargo build --release -p sf3-cart --bins --examples
//! cargo run --release -p sf3-cart --example loopback -- \
//!     --rom-dir <folder with sfiii3nr1.zip> --core <fbneo_libretro core> \
//!     [--players 3] [--first-to 1] [--retroarch <program>] [--host-seat "Player 1"]

use cabinet_cartridge::protocol::{
    decode, encode, FromProgram, Line, Me, Member, Paths, Role, SessionStart, ToProgram, Widget,
};
use cabinet_cartridge::Platform;
use serde_json::{json, Map, Value};
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

struct Options {
    rom_dir: String,
    core: String,
    players: usize,
    first_to: String,
    retroarch: Option<String>,
    host_seat: Option<String>,
}

fn options() -> Options {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let value = |flag: &str| {
        args.iter()
            .position(|arg| arg == flag)
            .and_then(|at| args.get(at + 1))
            .cloned()
    };
    let Some(rom_dir) = value("--rom-dir") else {
        eprintln!("--rom-dir is required");
        std::process::exit(64);
    };
    let Some(core) = value("--core") else {
        eprintln!("--core is required");
        std::process::exit(64);
    };
    Options {
        rom_dir,
        core,
        players: value("--players")
            .and_then(|value| value.parse().ok())
            .unwrap_or(3),
        first_to: value("--first-to").unwrap_or_else(|| "1".to_string()),
        retroarch: value("--retroarch"),
        host_seat: value("--host-seat"),
    }
}

enum Event {
    Out(usize, FromProgram),
    Exited(usize),
    Enter,
}

struct Instance {
    name: String,
    id: String,
    child: Child,
    stdin: ChildStdin,
    ui: Vec<Widget>,
}

fn stamp(started: Instant) -> String {
    format!("{:>7.1}s", started.elapsed().as_secs_f64())
}

fn describe(ui: &[Widget]) -> String {
    ui.iter()
        .map(|widget| match widget {
            Widget::Text { value } => value.clone(),
            Widget::Seats { slots } => slots
                .iter()
                .map(|slot| format!("{}={}", slot.label, slot.occupant.as_deref().unwrap_or("·")))
                .collect::<Vec<_>>()
                .join(" "),
            Widget::Score { left, right, label } => {
                format!("{left}–{right} ({})", label.as_deref().unwrap_or(""))
            }
            Widget::Queue { names } => format!("queue [{}]", names.join(", ")),
            Widget::Prompt { text, .. } => format!(">>> {text}"),
            Widget::Button { label, .. } => format!("[{label}]"),
        })
        .collect::<Vec<_>>()
        .join(" | ")
}

fn send(stdin: &mut ChildStdin, message: &ToProgram) {
    let _ = writeln!(stdin, "{}", encode(message));
    let _ = stdin.flush();
}

struct Launch {
    program: PathBuf,
    core: String,
    run: PathBuf,
    members: Vec<Member>,
    settings: Map<String, Value>,
}

impl Launch {
    fn start(&self, index: usize, events: &mpsc::Sender<Event>) -> Instance {
        let member = &self.members[index];
        let log = std::fs::File::create(self.run.join(format!("{}.log", member.name)))
            .expect("create the log");
        let mut child = Command::new(&self.program)
            .arg("--core")
            .arg(&self.core)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::from(log))
            .spawn()
            .expect("start sf3-cart");
        let mut stdin = child.stdin.take().unwrap();
        let stdout = child.stdout.take().unwrap();
        let tx = events.clone();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if let Line::Message(message) = decode::<FromProgram>(&line) {
                    let _ = tx.send(Event::Out(index, message));
                }
            }
            let _ = tx.send(Event::Exited(index));
        });
        send(
            &mut stdin,
            &ToProgram::SessionStart(SessionStart {
                role: if index == 0 { Role::Host } else { Role::Member },
                me: Me {
                    id: member.id.clone(),
                    name: member.name.clone(),
                },
                host: self.members[0].id.clone(),
                members: self.members.clone(),
                service: None,
                settings: self.settings.clone(),
                paths: Paths {
                    cartridge: self.run.display().to_string(),
                    data: self.run.join("data").display().to_string(),
                },
                platform: Platform::current().expect("a supported platform"),
            }),
        );
        Instance {
            name: member.name.clone(),
            id: member.id.clone(),
            child,
            stdin,
            ui: Vec::new(),
        }
    }
}

/// `sf3-cart` beside this example: examples build into `target/<profile>/examples/`, the
/// program into `target/<profile>/`.
fn sf3_cart_program() -> PathBuf {
    let name = format!("sf3-cart{}", std::env::consts::EXE_SUFFIX);
    let exe = std::env::current_exe().expect("the example's own path");
    let program = exe
        .parent()
        .and_then(|examples| examples.parent())
        .map(|profile| profile.join(&name))
        .filter(|program| program.is_file());
    match program {
        Some(program) => program,
        None => {
            eprintln!("build sf3-cart first: cargo build --release -p sf3-cart --bins --examples");
            std::process::exit(66);
        }
    }
}

fn main() {
    let options = options();
    let program = sf3_cart_program();
    let run = std::env::temp_dir().join(format!("sf3-loopback-{}", std::process::id()));
    std::fs::create_dir_all(run.join("data")).expect("create the run folder");
    let names: Vec<String> = (0..options.players)
        .map(|index| match index {
            0 => "host".to_string(),
            n => format!("player-{}", n + 1),
        })
        .collect();
    let members: Vec<Member> = names
        .iter()
        .enumerate()
        .map(|(index, name)| Member {
            id: format!("n{}", index + 1),
            name: name.clone(),
            address: "127.0.0.1".to_string(),
        })
        .collect();
    let mut settings = Map::new();
    settings.insert("rom_dir".into(), json!(options.rom_dir));
    settings.insert("first_to".into(), json!(options.first_to));
    if let Some(retroarch) = &options.retroarch {
        settings.insert("retroarch".into(), json!(retroarch));
    } else {
        settings.insert(
            "retroarch".into(),
            json!("/Applications/RetroArch.app/Contents/MacOS/RetroArch"),
        );
    }
    if let Some(seat) = &options.host_seat {
        settings.insert("host_seat".into(), json!(seat));
    }

    let started = Instant::now();
    println!("run folder: {}", run.display());
    let (events, inbox) = mpsc::channel();
    let launch = Launch {
        program,
        core: options.core.clone(),
        run: run.clone(),
        members: members.clone(),
        settings,
    };
    let tx = events.clone();
    std::thread::spawn(move || {
        let mut line = String::new();
        let _ = std::io::stdin().read_line(&mut line);
        let _ = tx.send(Event::Enter);
    });
    println!("press Enter to stop everyone");

    let mut instances: Vec<Instance> = Vec::new();
    let mut last_public: Vec<Value> = Vec::new();
    let mut next_start = Instant::now();
    let mut alive = 0;
    let mut stopping = false;
    loop {
        if !stopping && instances.len() < members.len() && Instant::now() >= next_start {
            let mut instance = launch.start(instances.len(), &events);
            println!("{} started {}", stamp(started), instance.name);
            for (other, public) in last_public.iter().enumerate() {
                if !public.is_null() {
                    send(
                        &mut instance.stdin,
                        &ToProgram::MemberState {
                            member_id: instances[other].id.clone(),
                            state: public.clone(),
                        },
                    );
                }
            }
            instances.push(instance);
            last_public.push(Value::Null);
            alive += 1;
            next_start = Instant::now() + Duration::from_secs(3);
        }
        if alive == 0 && (stopping || instances.len() == members.len()) {
            break;
        }
        let event = match inbox.recv_timeout(Duration::from_millis(200)) {
            Ok(event) => event,
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        };
        match event {
            Event::Enter if !stopping => {
                stopping = true;
                println!("{} stopping everyone", stamp(started));
                for instance in instances.iter_mut() {
                    send(&mut instance.stdin, &ToProgram::Stop {});
                }
            }
            Event::Enter => {}
            Event::Exited(index) => {
                alive -= 1;
                let status = instances[index].child.wait().ok();
                println!(
                    "{} {} exited ({})",
                    stamp(started),
                    instances[index].name,
                    status.map_or("?".to_string(), |status| status.to_string())
                );
            }
            Event::Out(index, FromProgram::State { public, ui }) => {
                if ui != instances[index].ui {
                    println!(
                        "{} {:<9} {}",
                        stamp(started),
                        instances[index].name,
                        describe(&ui)
                    );
                    instances[index].ui = ui;
                }
                if public != last_public[index] {
                    last_public[index] = public.clone();
                    let from = instances[index].id.clone();
                    for (other, instance) in instances.iter_mut().enumerate() {
                        if other != index {
                            send(
                                &mut instance.stdin,
                                &ToProgram::MemberState {
                                    member_id: from.clone(),
                                    state: public.clone(),
                                },
                            );
                        }
                    }
                }
            }
            Event::Out(index, FromProgram::Ready {}) => {
                println!("{} {} ready", stamp(started), instances[index].name);
            }
            Event::Out(index, FromProgram::Error { message, fatal }) => {
                println!(
                    "{} {} {}: {message}",
                    stamp(started),
                    instances[index].name,
                    if fatal { "FAILED" } else { "error" }
                );
            }
            Event::Out(index, FromProgram::Log { message, .. }) => {
                println!(
                    "{} {} log: {message}",
                    stamp(started),
                    instances[index].name
                );
            }
            Event::Out(_, _) => {}
        }
    }
    println!(
        "{} all stopped; logs are in {}",
        stamp(started),
        run.display()
    );
}
