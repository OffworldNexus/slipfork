//! The `features` verb is the CLI path that holds a project root and reads its `Forkfile`. It must
//! refuse a missing implicit `./<id>` folder on the same `Forkfile:L:C` line the daemon paths print,
//! and pass once the folder exists. Real disk under `/var/tmp`; the binary runs, no daemon boots.

use std::fs;
use std::path::Path;
use std::process::{Command, Output};

const MISSING_IMAGE: &str =
    "# forkfile: 0.1\n\nimage api {\n  service api {\n    port 8000\n  }\n}\n";

/// Runs `slipfork features` in `project` with every XDG and HOME path under `home`.
fn features(project: &Path, home: &Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_slipfork"))
        .arg("features")
        .current_dir(project)
        .env("HOME", home)
        .env("XDG_STATE_HOME", home.join("state"))
        .env("XDG_DATA_HOME", home.join("data"))
        .env("XDG_CONFIG_HOME", home.join("config"))
        .env("XDG_RUNTIME_DIR", home.join("run"))
        .output()
        .expect("run `slipfork features`")
}

/// Both streams, so the assertion sees the refusal wherever the verb writes it.
fn text(output: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

#[test]
fn features_refuses_a_missing_image_folder_on_the_one_line_forkfile_error() {
    let root = tempfile::Builder::new()
        .prefix("compile-in-features")
        .tempdir_in("/var/tmp")
        .expect("create a disk temp directory");
    let project = root.path().join("app");
    fs::create_dir_all(&project).expect("create the project");
    fs::write(project.join("Forkfile"), MISSING_IMAGE).expect("write the Forkfile");

    let refused = features(&project, root.path());
    let refused_text = text(&refused);
    assert!(!refused.status.success(), "{refused_text}");
    assert!(
        refused_text.contains("Forkfile:3:7: image `api` has no folder `./api`"),
        "{refused_text}"
    );
    assert!(
        refused_text.contains("next: create ./api, or name the folder: image api <dir> {"),
        "{refused_text}"
    );
    assert!(!refused_text.contains("\u{1b}["), "{refused_text}");

    fs::create_dir(project.join("api")).expect("create ./api");
    let present = features(&project, root.path());
    assert!(
        !text(&present).contains("has no folder"),
        "{}",
        text(&present)
    );
}
