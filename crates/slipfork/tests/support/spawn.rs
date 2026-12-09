//! The one refused-spawn diagnosis every slipfork lab shares. `Command::spawn` reports a missing
//! executable and a working directory `chdir` cannot enter as the same `NotFound`; this module
//! reads the facts on disk and says which one is actually missing.

#![allow(dead_code)]

use std::fs;
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::process::{Child, Command, Output};

/// The remedy for a refused spawn of the slipfork binary under test.
pub const SLIPFORK_HINT: &str =
    "the slipfork binary (CARGO_BIN_EXE_slipfork) or the command's working directory is missing";

/// `spawn`, `output` and `status` that panic with [`explain_spawn`]'s diagnosis on a refusal.
pub trait SpawnExplained {
    /// `Command::spawn`; a refused spawn panics with the full diagnosis and `hint`.
    fn spawn_explained(&mut self, hint: &str) -> Child;
    /// `Command::output`; a refused spawn panics with the full diagnosis and `hint`.
    fn output_explained(&mut self, hint: &str) -> Output;
}

impl SpawnExplained for Command {
    fn spawn_explained(&mut self, hint: &str) -> Child {
        self.spawn()
            .unwrap_or_else(|error| explain_spawn(self, &error, hint))
    }

    fn output_explained(&mut self, hint: &str) -> Output {
        self.output()
            .unwrap_or_else(|error| explain_spawn(self, &error, hint))
    }
}

/// Panics with every fact that tells a refused spawn apart. `NotFound` is either a missing
/// executable or a working directory `chdir` cannot enter, and `spawn` reports both the same way;
/// any other error keeps its own text. `hint` names the remedy for this call site.
pub fn explain_spawn(command: &Command, error: &io::Error, hint: &str) -> ! {
    let exe = Path::new(command.get_program());
    if error.kind() != io::ErrorKind::NotFound {
        panic!("cannot spawn {}: {error:?}\n  hint: {hint}", exe.display());
    }
    let cwd = command.get_current_dir().map_or_else(
        || std::env::current_dir().unwrap_or_default(),
        Path::to_path_buf,
    );
    // A bare name (`script`) is resolved through PATH; its cwd-relative facts would describe the
    // wrong file, so they are only gathered for a path-qualified executable.
    let facts = match exe.parent().filter(|parent| !parent.as_os_str().is_empty()) {
        None => "exe: bare name, PATH lookup not checked (exists()/metadata skipped)".to_string(),
        Some(parent) => {
            let entry = match fs::symlink_metadata(exe) {
                Ok(meta) => format!(
                    "len={} mode={:o} nlink={} ino={} mtime={}",
                    meta.len(),
                    meta.mode(),
                    meta.nlink(),
                    meta.ino(),
                    meta.mtime()
                ),
                Err(why) => format!("absent ({why})"),
            };
            let listing = match fs::read_dir(parent) {
                Ok(entries) => format!(
                    "{} read_dir ok, {} entries",
                    parent.display(),
                    entries.count()
                ),
                Err(why) => format!("{} read_dir err: {why}", parent.display()),
            };
            format!(
                "exe.exists()={} read_link={:?}\n  exe: {entry}\n  exe parent: {listing}",
                exe.exists(),
                fs::read_link(exe)
            )
        }
    };
    let loadavg = fs::read_to_string("/proc/loadavg").map_or_else(
        |why| format!("unreadable ({why})"),
        |text| {
            text.split_whitespace()
                .take(3)
                .collect::<Vec<_>>()
                .join(" ")
        },
    );
    panic!(
        "cannot spawn {}: {error:?}\n  cwd: {} is_dir={}\n  {facts}\n  loadavg: {loadavg}\n  hint: {hint}",
        exe.display(),
        cwd.display(),
        cwd.is_dir(),
    );
}
