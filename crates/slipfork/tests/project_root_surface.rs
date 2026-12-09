//! Daemonless proof that the project verbs read the nearest `Forkfile` above the working directory,
//! the way git finds `.git`: the real `slipfork` binary, real folders under `/var/tmp`, and no
//! daemon. Every refusal happens before a daemon is contacted, so nothing here is mocked.

#[path = "support/spawn.rs"]
mod spawn;

use crate::spawn::{SLIPFORK_HINT, SpawnExplained};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{SystemTime, UNIX_EPOCH};

const ANSI: &str = "\u{1b}[";
const NO_PROJECT_NEXT: &str = "create a `Forkfile` in your project folder, then run `slipfork up`";

/// A Forkfile whose only diagnostic sits on `line`: an unknown top-level resource.
fn invalid_forkfile(line: usize) -> String {
    format!(
        "# forkfile: 0.1\n{}bogus api {{\n}}\n",
        "\n".repeat(line - 2)
    )
}

/// One disk-backed scratch root with its own HOME and XDG folders, removed on drop.
struct Lab {
    root: PathBuf,
}

impl Lab {
    fn new(prefix: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock reads after the epoch")
            .as_nanos();
        let root = PathBuf::from("/var/tmp").join(format!(
            "slipfork-root-{prefix}-{}-{nanos}",
            std::process::id()
        ));
        for dir in ["home", "run", "state", "config"] {
            fs::create_dir_all(root.join(dir)).expect("create the scratch folders");
        }
        Self { root }
    }

    /// Creates `relative` under the scratch root and returns its absolute path.
    fn folder(&self, relative: &str) -> PathBuf {
        let path = self.root.join(relative);
        fs::create_dir_all(&path).expect("create the project folder");
        path
    }

    fn slipfork(&self, cwd: &Path, args: &[&str], no_color: bool) -> Output {
        let mut command = Command::new(env!("CARGO_BIN_EXE_slipfork"));
        command
            .args(args)
            .current_dir(cwd)
            .env("HOME", self.root.join("home"))
            .env("XDG_RUNTIME_DIR", self.root.join("run"))
            .env("XDG_STATE_HOME", self.root.join("state"))
            .env("XDG_CONFIG_HOME", self.root.join("config"))
            .env_remove("NO_COLOR");
        if no_color {
            command.env("NO_COLOR", "1");
        }
        command.output_explained(SLIPFORK_HINT)
    }
}

impl Drop for Lab {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn combined(output: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

#[test]
fn up_from_a_subfolder_reads_the_ancestor_forkfile() {
    let lab = Lab::new("ancestor");
    let root = lab.folder("notes");
    fs::write(root.join("Forkfile"), invalid_forkfile(3)).expect("seed the root Forkfile");
    let deep = lab.folder("notes/api/deep");

    let output = lab.slipfork(&deep, &["up"], true);
    let text = combined(&output);
    assert!(!output.status.success(), "{text}");
    assert!(
        text.contains("Forkfile:3:"),
        "the ancestor's diagnostic proves the ancestor was read:\n{text}"
    );
    assert!(!text.contains("cannot read"), "{text}");
}

#[test]
fn the_nearest_forkfile_wins_over_an_ancestor() {
    let lab = Lab::new("nearest");
    let root = lab.folder("notes");
    fs::write(root.join("Forkfile"), invalid_forkfile(3)).expect("seed the root Forkfile");
    let api = lab.folder("notes/api");
    fs::write(api.join("Forkfile"), invalid_forkfile(5)).expect("seed the nested Forkfile");
    let deep = lab.folder("notes/api/deep");

    let from_deep = combined(&lab.slipfork(&deep, &["up"], true));
    assert!(from_deep.contains("Forkfile:5:"), "{from_deep}");
    assert!(!from_deep.contains("Forkfile:3:"), "{from_deep}");

    let from_root = combined(&lab.slipfork(&root, &["up"], true));
    assert!(from_root.contains("Forkfile:3:"), "{from_root}");
}

#[test]
fn no_forkfile_anywhere_refuses_in_one_line_and_names_every_folder() {
    let lab = Lab::new("none");
    let deep = lab.folder("bare/api/deep");

    let output = lab.slipfork(&deep, &["up"], true);
    assert_eq!(output.status.code(), Some(1), "{}", combined(&output));
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    let lines: Vec<&str> = stderr
        .lines()
        .filter(|line| !line.trim().is_empty())
        .collect();
    assert_eq!(
        lines.len(),
        2,
        "one error line and one next line:\n{stderr}"
    );
    assert!(
        lines[0].starts_with(&format!(
            "error: no Forkfile in {} or any parent folder (searched: {}, {}, ",
            deep.display(),
            deep.display(),
            deep.parent().expect("a parent folder").display()
        )),
        "{stderr}"
    );
    assert_eq!(lines[1], format!("next: {NO_PROJECT_NEXT}"), "{stderr}");
}

#[test]
fn the_json_refusal_has_the_error_object_shape() {
    let lab = Lab::new("json");
    let deep = lab.folder("bare/api/deep");

    let output = lab.slipfork(&deep, &["up", "--json"], true);
    assert_eq!(output.status.code(), Some(1), "{}", combined(&output));
    let body = if output.stdout.is_empty() {
        &output.stderr
    } else {
        &output.stdout
    };
    let value: serde_json::Value =
        serde_json::from_slice(body).expect("the refusal is one JSON object");
    assert_eq!(value["error"]["code"], "forkfile", "{value}");
    assert!(
        value["error"]["message"]
            .as_str()
            .is_some_and(|message| message.starts_with("no Forkfile in ")),
        "{value}"
    );
    assert_eq!(value["error"]["next"], NO_PROJECT_NEXT, "{value}");
}

#[test]
fn piped_and_no_color_output_carries_zero_escapes() {
    let lab = Lab::new("plain");
    let root = lab.folder("notes");
    fs::write(root.join("Forkfile"), invalid_forkfile(3)).expect("seed the root Forkfile");
    let deep = lab.folder("notes/api/deep");

    for no_color in [true, false] {
        let invalid = lab.slipfork(&deep, &["up"], no_color);
        assert!(!combined(&invalid).contains(ANSI), "{}", combined(&invalid));
        let missing = lab.slipfork(&lab.folder("bare/x"), &["up"], no_color);
        assert!(!combined(&missing).contains(ANSI), "{}", combined(&missing));
    }
}
