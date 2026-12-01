pub mod constants;
mod lobby;
mod mute;
pub mod netplay;
#[allow(dead_code)]
pub mod results;
pub mod retroarch;
mod rotation;
mod session;
pub mod sets;
mod settings;
mod ui;
pub mod util;

use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};

pub const USAGE: &str =
    "usage: sf3-cart --core <fbneo core>   (session; reads the cartridge protocol on stdin)
       sf3-cart uninstall <data dir>";

/// Remove any core this cartridge placed in RetroArch's cores folder, for every member that ran
/// on this machine.
pub fn uninstall(data: &Path) -> i32 {
    let Ok(entries) = std::fs::read_dir(data.join("instances")) else {
        return 0;
    };
    for entry in entries.flatten() {
        session::remove_placed(&entry.path());
    }
    0
}

pub fn run(args: &[String], input: impl BufRead + Send + 'static, output: impl Write) -> i32 {
    util::init_logging();
    match args {
        [command, data] if command == "uninstall" => uninstall(Path::new(data)),
        [flag, core] if flag == "--core" => session::run(&PathBuf::from(core), input, output),
        _ => {
            log::error!("{USAGE}");
            64
        }
    }
}
