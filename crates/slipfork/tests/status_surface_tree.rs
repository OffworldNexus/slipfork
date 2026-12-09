//! Status surface: the tree contract, orphaned pods, and the fork lineage tree.
#![recursion_limit = "256"]

#[path = "support/spawn.rs"]
mod spawn;

#[path = "support/status_surface.rs"]
mod support;
use support::*;

use std::fs;
use std::path::PathBuf;

use serde_json::json;
use slipfork::status::{self, Options};

#[test]
fn orphaned_pods_render_yellow_and_serialize() {
    let orphaned = reply(json!({
        "worlds": [{
            "project": "/home/me/demo", "path": "/home/me/demo", "world": "demo",
            "url": "http://demo.localhost", "supervisor_pid": 1, "alive": true,
            "booting": false,
            "services": [
                { "id": "api", "kind": "service", "running": true, "port": 8000 },
                { "id": "beta", "kind": "service", "running": true, "orphaned": true }
            ]
        }]
    }));
    let plain = status::render(&orphaned, &Options::new(false));
    assert!(plain.contains("orphaned"), "{plain}");
    let coloured = status::render(&orphaned, &Options::new(true));
    assert!(
        coloured.contains("\u{1b}[33morphaned\u{1b}[0m"),
        "orphaned must be bold yellow: {coloured}"
    );
    let value = serde_json::to_value(&orphaned).expect("ps reply serializes");
    assert_eq!(value["worlds"][0]["services"][1]["orphaned"], true);
    let defaulted = reply(json!({
        "worlds": [{
            "project": "/home/me/demo", "path": "/home/me/demo", "world": "demo",
            "url": "http://demo.localhost", "supervisor_pid": 1, "alive": true,
            "booting": false,
            "services": [{ "id": "api", "kind": "service", "running": true }]
        }]
    }));
    assert!(!defaulted.worlds[0].services[0].orphaned);
}

#[test]
fn the_tree_contract_holds_for_every_row_shape() {
    let text = status::render(
        &demo_reply(),
        &Options::new(false).with_home(Some(PathBuf::from("/home/me"))),
    );
    assert!(text.starts_with("● demo       ~/projects/demo\n"), "{text}");
    for (prefix, state) in [
        ("  ├─ http://demo.localhost", ""),
        ("  │  ├─ /api  ->  api", "running"),
        ("  │  └─ /     ->  front", "running"),
        ("  ├─ http://mail.demo.localhost", ""),
        ("  │  └─ /     ->  mailpit", "running"),
        ("  ├─ http://uploads.demo.localhost", ""),
        ("  │  └─ /     ->  uploads  s3 (private)", "running"),
        ("  ├─ http://assets.demo.localhost", ""),
        ("  │  └─ /     ->  assets   s3 (public-read)", "running"),
        ("  └─ support", ""),
        ("     ├─ service      worker", "running"),
        ("     ├─ postgres 18  pg", "running"),
        ("     │  └─ app_db", ""),
        ("     └─ valkey 7     cache", "running"),
    ] {
        let line = text
            .lines()
            .find(|line| line.starts_with(prefix))
            .unwrap_or_else(|| panic!("missing `{prefix}` in:\n{text}"));
        if !state.is_empty() {
            assert!(
                line.trim_end().ends_with(state),
                "`{prefix}` lost its `{state}` state: `{line}`"
            );
        }
    }
    assert!(
        text.contains("● feat-auth  ~/projects/demo/.forks/feat-auth"),
        "{text}"
    );
    assert!(!text.contains("  └─ forks"), "{text}");
    assert!(!text.contains(":8000"), "{text}");
    assert!(!text.contains(":8333"), "{text}");
    assert!(!text.contains("12m"), "{text}");
    assert!(!text.contains("4m"), "{text}");
    assert!(!text.contains("assets-cdn"), "{text}");
    assert!(!text.contains(ANSI), "plain renders emit zero ANSI: {text}");
}

#[test]
fn crashed_rows_render_a_bold_red_failed_state() {
    let reply = reply(json!({
        "worlds": [{
            "project": "/home/me/demo", "path": "/home/me/demo", "world": "demo",
            "url": "http://demo.localhost", "supervisor_pid": 1, "alive": true,
            "booting": false,
            "services": [
                { "id": "pg", "kind": "postgres", "running": false, "port": 5432, "version": "18",
                  "databases": ["app_db"] },
                { "id": "uploads", "kind": "s3", "running": false, "port": 8333 }
            ]
        }]
    }));
    let plain = status::render(&reply, &Options::new(false));
    assert!(plain.contains("postgres 18  pg  failed"), "{plain}");
    assert!(plain.contains("uploads  s3 (private)  failed"), "{plain}");
    assert!(
        plain.contains("        └─ app_db\n"),
        "a database child sits under its postgres row: {plain}"
    );
    let colored = status::render(&reply, &Options::new(true));
    assert!(colored.contains("\u{1b}[31mfailed\u{1b}[0m"), "{colored}");
    assert!(
        colored.contains("\u{1b}[38;5;244mapp_db\u{1b}[0m"),
        "the database child is grey (`meta`): {colored}"
    );
}

#[test]
fn mixed_short_and_long_names_keep_the_columns_aligned() {
    let reply = reply(json!({
        "worlds": [{
            "project": "/home/me/demo", "path": "/home/me/demo", "world": "demo",
            "url": "http://demo.localhost", "supervisor_pid": 1, "alive": true,
            "booting": false,
            "services": [
                { "id": "api", "kind": "service", "running": true },
                { "id": "an-extremely-long-service-name", "kind": "service", "running": true }
            ]
        }]
    }));
    let text = status::render(&reply, &Options::new(false));
    let state_column = |needle: &str| {
        text.lines()
            .find(|line| line.contains(needle))
            .and_then(|line| line.find("running"))
            .unwrap_or_else(|| panic!("no running row for {needle}: {text}"))
    };
    assert_eq!(
        state_column("service  api "),
        state_column("an-extremely-long-service-name"),
        "{text}"
    );
}

#[test]
fn a_forty_character_fork_name_never_shears() {
    let long = "feature-with-a-very-long-name-0123456789";
    assert_eq!(long.chars().count(), 40);
    let reply = reply(json!({
        "worlds": [{
            "project": "/home/me/demo", "path": "/home/me/demo", "world": "demo",
            "url": "http://demo.localhost", "supervisor_pid": 1, "alive": true,
            "booting": false,
            "services": [{ "id": "api", "kind": "service", "running": true, "port": 8000 }],
            "forks": [{
                "project": format!("/home/me/demo/.forks/{long}"),
                "path": format!("/home/me/demo/.forks/{long}"),
                "world": format!("{long}--demo"),
                "fork": long,
                "url": format!("http://{long}--demo.localhost"),
                "state": "stopped", "alive": false, "booting": false,
                "services": []
            }]
        }]
    }));
    let text = status::render(
        &reply,
        &Options::new(false).with_home(Some("/home/me".into())),
    );
    assert!(text.contains(long), "the full name must survive: {text}");
    let live = text
        .lines()
        .find(|line| line.starts_with("● demo"))
        .unwrap_or_else(|| panic!("missing the live world header: {text}"));
    let stopped = text
        .lines()
        .find(|line| line.starts_with("○ "))
        .unwrap_or_else(|| panic!("missing the stopped fork row: {text}"));
    assert_eq!(
        column_start(stopped, long),
        column_start(live, "demo"),
        "a long stopped fork keeps the world name column: {text}"
    );
    assert_eq!(
        column_start(stopped, &format!("~/demo/.forks/{long}")),
        column_start(live, "~/demo"),
        "a long stopped fork keeps the world path column: {text}"
    );
}

#[test]
fn scoping_the_project_root_keeps_the_three_deep_tree_once() {
    let root = scratch("scope-lineage");
    let demo = root.join("demo");
    let forks = demo.join(".forks");
    for path in [
        &demo,
        &forks.join("bonjour"),
        &forks.join("salut"),
        &forks.join("merci"),
    ] {
        fs::create_dir_all(path).expect("create the lab project");
        fs::write(path.join("Forkfile"), "# forkfile: 0.1\n").expect("write the Forkfile");
    }
    let mut bonjour = slipfork::ps::PsWorld {
        project: forks.join("bonjour"),
        path: forks.join("bonjour"),
        world: "bonjour--demo".to_owned(),
        fork: Some("bonjour".to_owned()),
        state: slipfork::ps::PsWorldState::Stopped,
        lineage: vec!["demo".to_owned()],
        ..slipfork::ps::PsWorld::default()
    };
    let mut salut = slipfork::ps::PsWorld {
        project: forks.join("salut"),
        path: forks.join("salut"),
        world: "salut--demo".to_owned(),
        fork: Some("salut".to_owned()),
        lineage: vec!["bonjour".to_owned(), "demo".to_owned()],
        ..slipfork::ps::PsWorld::default()
    };
    let merci = slipfork::ps::PsWorld {
        project: forks.join("merci"),
        path: forks.join("merci"),
        world: "merci--demo".to_owned(),
        fork: Some("merci".to_owned()),
        lineage: vec!["salut".to_owned(), "bonjour".to_owned(), "demo".to_owned()],
        ..slipfork::ps::PsWorld::default()
    };
    salut.forks.push(merci);
    bonjour.forks.push(salut);
    let mut reply = slipfork::ps::PsReply::default();
    let mut root_row = slipfork::ps::PsWorld {
        project: demo.clone(),
        path: demo.clone(),
        world: "demo".to_owned(),
        ..slipfork::ps::PsWorld::default()
    };
    root_row.forks.push(bonjour);
    reply.worlds.push(root_row);

    let scoped = status::scope(&reply, &slipfork_world::ProjectScope::resolve(&demo));
    let names: Vec<&str> = scoped.worlds[0]
        .forks
        .iter()
        .map(|fork| fork.fork.as_deref().unwrap_or("root"))
        .collect();
    assert_eq!(
        names,
        vec!["bonjour"],
        "the tree keeps its shape: {scoped:?}"
    );
    assert_eq!(scoped.worlds[0].forks[0].forks.len(), 1);
    let inside = status::scope(
        &reply,
        &slipfork_world::ProjectScope::resolve(&forks.join("salut")),
    );
    assert!(
        inside.worlds[0].forks.is_empty(),
        "one fork only: {inside:?}"
    );
    assert_eq!(inside.worlds[0].fork.as_deref(), Some("salut"));
    let text = status::render(&scoped, &Options::new(false).with_home(Some(root.clone())));
    let headers = |name: &str| {
        text.lines()
            .filter(|line| {
                line.starts_with(&format!("● {name} ")) || line.starts_with(&format!("○ {name} "))
            })
            .count()
    };
    for name in ["bonjour", "salut", "merci"] {
        assert_eq!(headers(name), 1, "{name} renders exactly once: {text}");
    }
    fs::remove_dir_all(&root).expect("remove the scratch lab");
}

#[test]
fn a_three_deep_lineage_prints_dim_left_arrows() {
    let reply = reply(json!({
        "worlds": [{
            "project": "/home/me/test1", "path": "/home/me/test1", "world": "test1",
            "url": "http://test1.localhost", "supervisor_pid": 1, "alive": true,
            "booting": false,
            "services": [],
            "forks": [{
                "project": "/home/me/test1/.forks/bonjour",
                "path": "/home/me/test1/.forks/bonjour",
                "world": "bonjour--test1", "fork": "bonjour",
                "url": "http://bonjour--test1.localhost",
                "supervisor_pid": 2, "alive": true, "booting": false,
                "lineage": ["test1"],
                "services": [],
                "forks": [{
                    "project": "/home/me/test1/.forks/salut",
                    "path": "/home/me/test1/.forks/salut",
                    "world": "salut--test1", "fork": "salut",
                    "url": "http://salut--test1.localhost",
                    "supervisor_pid": 3, "alive": true, "booting": false,
                    "lineage": ["bonjour", "test1"],
                    "services": [],
                    "forks": [{
                        "project": "/home/me/test1/.forks/merci",
                        "path": "/home/me/test1/.forks/merci",
                        "world": "merci--test1", "fork": "merci",
                        "url": "http://merci--test1.localhost",
                        "supervisor_pid": 4, "alive": true, "booting": false,
                        "lineage": ["salut", "bonjour", "test1"],
                        "services": []
                    }]
                }]
            }]
        }]
    }));
    let home = Some(PathBuf::from("/home/me"));
    let text = status::render(&reply, &Options::new(false).with_home(home.clone()));
    for (name, lineage) in [
        ("bonjour", "← test1"),
        ("salut", "← bonjour ← test1"),
        ("merci", "← salut ← bonjour ← test1"),
    ] {
        let line = text
            .lines()
            .find(|line| line.starts_with(&format!("● {name} ")))
            .unwrap_or_else(|| panic!("missing the {name} header: {text}"));
        assert!(line.ends_with(lineage), "{name} lineage: {line}");
    }
    assert!(
        !text.contains(ANSI),
        "lineage is plain without colour: {text}"
    );
    let root = text
        .lines()
        .find(|line| line.starts_with("● test1"))
        .expect("the root header");
    assert!(!root.contains('←'), "a root has no lineage: {root}");
    let coloured = status::render(&reply, &Options::new(true).with_home(home));
    assert!(
        coloured.contains("\u{1b}[38;5;244m← bonjour ← test1\u{1b}[0m"),
        "lineage must be grey (`meta`): {coloured}"
    );
}
