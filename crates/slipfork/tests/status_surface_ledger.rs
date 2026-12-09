//! Status surface: the offline ledger reader, ports and ages, the empty state, and the ANSI matrix.
#![recursion_limit = "256"]

#[path = "support/spawn.rs"]
mod spawn;

#[path = "support/status_surface.rs"]
mod support;
use crate::spawn::{SLIPFORK_HINT, SpawnExplained};
use support::*;

use std::fs;
use std::path::Path;
use std::process::Command;

use serde_json::{Value, json};
use slipfork::status::{self, Options};
use slipfork_world::{ForkLedger, ForkName, ForkRequest, RootRequest, StatePaths, WorldName};

#[test]
fn the_offline_reader_renders_the_ledger_and_splices_a_dropped_parent() {
    let root = scratch("offline-ledger");
    let project = root.join("test1");
    for name in ["bonjour", "salut", "merci", "ghost"] {
        let checkout = project.join(".forks").join(name);
        fs::create_dir_all(&checkout).expect("create the fork checkout");
        fs::write(
            checkout.join("Forkfile"),
            format!("# forkfile: 0.1\n# {name}\n"),
        )
        .expect("write the fork Forkfile");
    }
    fs::write(project.join("Forkfile"), "# forkfile: 0.1\n# test1\n")
        .expect("write the root Forkfile");
    let state = root.join("state/slipfork");
    fs::create_dir_all(&state).expect("create the state directory");
    // `sun_path` is 108 bytes: the pods socket needs a short runtime directory.
    let runtime = tempfile::Builder::new()
        .prefix("sf")
        .tempdir_in("/var/tmp")
        .expect("create the runtime directory");
    let paths = StatePaths::new(state.clone());
    let lock = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(state.join("daemon.lock"))
        .expect("open the daemon lock");
    let ledger = ForkLedger::open_writer(paths, lock).expect("open the ledger writer");
    let test1 = ledger
        .register_root(RootRequest {
            name: WorldName::parse("test1").expect("valid world name"),
            checkout_path: project.clone(),
            store_root: root.join("store"),
            now_ms: 1,
        })
        .expect("register the root");
    ledger.mark_stopped(test1.id, 2).expect("stop the root");
    let mut parent = test1.id;
    let mut bonjour_id = 0;
    let now = |step: i64| 10 + step;
    let fork = |name: &str, parent_id: i64, step: i64| {
        ledger
            .begin_fork(ForkRequest {
                root_id: test1.id,
                name: ForkName::parse(name).expect("valid fork name"),
                parent_id,
                runtime_dir: runtime.path().to_path_buf(),
                branch: name.to_owned(),
                now_ms: now(step),
            })
            .expect("begin the fork")
    };
    for (step, name) in ["bonjour", "salut", "merci"].into_iter().enumerate() {
        let row = fork(name, parent, step as i64);
        if name == "bonjour" {
            bonjour_id = row.world_id;
        }
        ledger
            .mark_stopped(row.world_id, now(step as i64 + 1))
            .expect("stop the fork");
        parent = row.world_id;
    }
    // A vanished checkout is the one `!` row; a `creating` row is not a world yet.
    let ghost = fork("ghost", test1.id, 8);
    ledger
        .mark_stopped(ghost.world_id, now(9))
        .expect("stop ghost");
    ledger
        .mark_broken(ghost.world_id, "checkout missing", now(10))
        .expect("mark ghost broken");
    fs::remove_dir_all(project.join(".forks/ghost")).expect("remove the ghost checkout");
    let wip = fork("wip", test1.id, 11);
    assert_eq!(wip.name, "wip", "the half-created fork stays `creating`");

    // The pure reader: root first, lineage immediate-parent-first, and no phantom rows.
    let reply = status::offline(&state).expect("read the ledger");
    assert_eq!(reply.worlds.len(), 1, "one root: {reply:?}");
    let salut = reply.worlds[0].forks[0].forks[0].clone();
    assert_eq!(salut.fork.as_deref(), Some("salut"));
    assert_eq!(
        salut.lineage,
        vec!["bonjour".to_owned(), "test1".to_owned()]
    );
    let merci = salut.forks[0].clone();
    assert_eq!(
        merci.lineage,
        vec!["salut".to_owned(), "bonjour".to_owned(), "test1".to_owned()]
    );
    let home = Some(root.clone());
    let text = status::render(&reply, &Options::new(false).with_home(home.clone()));
    assert!(
        text.contains("○ salut") && text.contains("stopped  ← bonjour ← test1"),
        "{text}"
    );
    assert!(
        text.contains("✗ ghost")
            && text.contains("! checkout missing — run `slipfork drop ghost`, or run `slipfork gc` to delete the gone-checkout worlds it can (preview with `--dry-run`)"),
        "{text}"
    );
    assert_eq!(text.matches("! checkout missing").count(), 1, "{text}");
    assert!(!text.contains("wip") && !text.contains(ANSI), "{text}");
    assert!(
        reply.worlds[0]
            .forks
            .iter()
            .all(|fork| fork.fork.as_deref() != Some("wip")),
        "a creating row is not a world yet: {reply:?}"
    );

    // The CLI with no daemon reads the same rows; `--json` keeps the typed schema unchanged.
    let output = isolated(&root, &["status"]);
    assert!(output.status.success(), "{output:?}");
    let stdout = String::from_utf8(output.stdout).expect("status is UTF-8");
    assert!(
        stdout.contains("○ test1") && stdout.contains("← bonjour ← test1"),
        "{stdout}"
    );
    // Inside a fork checkout, `ps` prints that one row under its canonical `<fork>--<root>` id.
    let inside = isolated_in(&root, &project.join(".forks/salut"), &["ps"]);
    assert!(inside.status.success(), "{inside:?}");
    let inside = String::from_utf8(inside.stdout).expect("ps is UTF-8");
    assert!(
        inside.starts_with("○ salut--test1  ") && inside.lines().count() == 1,
        "{inside}"
    );
    let json = isolated(&root, &["status", "--json"]);
    let parsed: Value = serde_json::from_slice(&json.stdout).expect("status --json parses");
    assert_eq!(parsed["worlds"][0]["world"], "test1");
    assert_eq!(parsed["worlds"][0]["forks"][0]["fork"], "bonjour");
    assert!(parsed["worlds"][0].get("stopped_forks").is_none());

    // Dropping `bonjour` splices `salut` to the root; `merci` keeps re-parented lineage.
    ledger
        .delete_world_row(bonjour_id)
        .expect("drop bonjour splices its child");
    let spliced = status::offline(&state).expect("read the spliced ledger");
    let salut = spliced.worlds[0]
        .forks
        .iter()
        .find(|fork| fork.fork.as_deref() == Some("salut"))
        .expect("salut is reparented onto the root")
        .clone();
    assert_eq!(salut.fork.as_deref(), Some("salut"));
    assert_eq!(
        salut.lineage,
        vec!["test1".to_owned()],
        "salut is re-parented"
    );
    assert_eq!(
        salut.forks[0].lineage,
        vec!["salut".to_owned(), "test1".to_owned()],
        "merci follows the splice"
    );
    let text = status::render(&spliced, &Options::new(false).with_home(home));
    assert!(text.contains("stopped  ← test1"), "{text}");

    drop(ledger);
    fs::remove_dir_all(&root).expect("remove the scratch lab");
}

#[test]
fn ports_and_ages_stay_in_json_but_never_in_the_human_tree() {
    let reply = demo_reply();
    let plain = status::render(
        &reply,
        &Options::new(false).with_home(Some("/home/me".into())),
    );
    for hidden in [":8000", ":8025", ":8333", ":5432", "12m", "4m"] {
        assert!(
            !plain.contains(hidden),
            "human output leaked `{hidden}`: {plain}"
        );
    }
    let value = serde_json::to_value(&reply).expect("ps reply serializes");
    assert_eq!(value["worlds"][0]["started_at_ms"], 1_000_000_000_u64);
    assert_eq!(value["worlds"][0]["services"][0]["port"], 8000);
    assert_eq!(value["worlds"][0]["services"][7]["orphaned"], false);
    assert_eq!(
        value["worlds"][0]["services"][4]["databases"],
        serde_json::json!(["app_db"])
    );
    assert!(
        plain.lines().any(|line| line.ends_with("└─ app_db")),
        "the database child renders in the human tree: {plain}"
    );
    let colored = status::render(&reply, &Options::new(true));
    assert!(
        colored.contains(ANSI),
        "a colour render must style: {colored}"
    );
}

#[test]
fn the_empty_state_is_dim_and_exits_zero() {
    assert_eq!(
        status::render(&slipfork::ps::PsReply::default(), &Options::new(false)),
        "○ No worlds running\n"
    );
    let hint = status::no_world_line(
        Path::new("/var/tmp/elsewhere"),
        Some(Path::new("/var/tmp")),
        false,
    );
    assert_eq!(hint, "○ No world for ~/elsewhere\n");
    let root = scratch("empty");
    for args in [vec![], vec!["status"], vec!["ps"]] {
        let output = isolated(&root, &args);
        assert!(output.status.success(), "empty state must exit 0: {args:?}");
        assert_eq!(
            String::from_utf8(output.stdout).expect("status is UTF-8"),
            "○ No worlds running\n"
        );
    }
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn an_unreadable_ledger_fails_closed_with_one_remedy() {
    let root = scratch("bad-ledger");
    // `state.db` exists but is not a database: the reader must name it, never print an empty tree.
    fs::create_dir_all(root.join("state/slipfork/state.db"))
        .expect("plant a directory at the path");
    let output = isolated(&root, &["status"]);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(stderr.matches("error:").count(), 1, "{stderr}");
    assert_eq!(stderr.matches("next:").count(), 1, "{stderr}");
    assert!(stderr.contains("state.db"), "{stderr}");
    assert!(!String::from_utf8_lossy(&output.stdout).contains("No worlds running"));
    let json = isolated(&root, &["status", "--json"]);
    let parsed: Value = serde_json::from_slice(&json.stdout).expect("the error object parses");
    assert_eq!(parsed["error"]["code"], "status-ledger");
    assert!(parsed["error"]["next"].is_string(), "{parsed}");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn json_and_non_tty_matrix_emits_zero_ansi() {
    let root = scratch("ansi");
    type Case<'a> = (&'a [&'a str], &'a [(&'a str, &'a str)]);
    let cases: [Case<'_>; 4] = [
        (&["status"], &[]),
        (&["status"], &[("TERM", "dumb")]),
        (&["status", "--json"], &[]),
        (&["ps"], &[]),
    ];
    for (args, envs) in cases {
        let mut command = Command::new(env!("CARGO_BIN_EXE_slipfork"));
        command
            .args(args)
            .current_dir(&root)
            .env("HOME", root.join("home"))
            .env("XDG_CONFIG_HOME", root.join("config"))
            .env("XDG_RUNTIME_DIR", root.join("run"))
            .env("XDG_STATE_HOME", root.join("state"))
            .env_remove("NO_COLOR")
            .env("TERM", "xterm-256color");
        for (key, value) in envs {
            command.env(key, value);
        }
        let output = command.output_explained(SLIPFORK_HINT);
        assert!(
            !String::from_utf8_lossy(&output.stdout).contains(ANSI),
            "{args:?} with {envs:?} emitted ANSI"
        );
    }
    let json = isolated(&root, &["status", "--json"]);
    let parsed: Value = serde_json::from_slice(&json.stdout).expect("status --json parses");
    assert_eq!(parsed["worlds"], json!([]));
    let _ = fs::remove_dir_all(&root);
}
