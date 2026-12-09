//! Status surface: stopped forks, honest problems, and the down-root tree.
#![recursion_limit = "256"]

#[path = "support/spawn.rs"]
mod spawn;

#[path = "support/status_surface.rs"]
mod support;
use support::*;

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::json;
use slipfork::status::{self, Options};

#[test]
fn stopped_forks_and_honest_problems_render_without_fabrication() {
    let home = Some(PathBuf::from("/home/me"));
    let stopped = reply(json!({
        "worlds": [{
            "project": "/home/me/demo", "path": "/home/me/demo", "world": "demo",
            "url": "http://demo.localhost", "supervisor_pid": 11, "alive": true,
            "booting": false,
            "services": [{ "id": "api", "kind": "service", "running": true }],
            "forks": [{
                "project": "/home/me/demo/.forks/feat-auth",
                "path": "/home/me/demo/.forks/feat-auth",
                "world": "feat-auth--demo",
                "fork": "feat-auth",
                "url": "http://feat-auth--demo.localhost",
                "state": "stopped", "alive": false, "booting": false,
                "lineage": ["demo"],
                "services": []
            }]
        }]
    }));
    let plain = status::render(&stopped, &Options::new(false).with_home(home.clone()));
    assert!(
        plain.contains("○ feat-auth  ~/demo/.forks/feat-auth  stopped  ← demo"),
        "a stopped ledger row renders grey (`meta`) with its lineage: {plain}"
    );
    assert!(
        plain.contains("api") && plain.contains("running"),
        "{plain}"
    );
    assert!(
        !plain.contains(ANSI),
        "plain renders emit zero ANSI: {plain}"
    );
    let coloured = status::render(&stopped, &Options::new(true).with_home(home.clone()));
    assert!(coloured.contains("\u{1b}[38;5;244m○ "), "{coloured}");
    assert!(
        coloured.contains("\u{1b}[33mstopped\u{1b}[0m"),
        "{coloured}"
    );
    // A cwd outside any project root fails closed: no legacy path match resurrects a row.
    assert!(
        status::scope(
            &stopped,
            &slipfork_world::ProjectScope::resolve(Path::new("/home/me/demo/.forks/feat-auth")),
        )
        .worlds
        .is_empty(),
        "a missing project root never fabricates a scoped world"
    );

    let invalid = reply(json!({
        "worlds": [{
            "project": "/home/me/demo", "path": "/home/me/demo", "world": "demo",
            "url": "http://demo.localhost", "supervisor_pid": 11, "alive": true,
            "booting": false,
            "problem": "Forkfile invalid: 3:1: unknown resource",
            "services": [{ "id": "api", "kind": "service", "running": true }]
        }]
    }));
    let text = status::render(&invalid, &Options::new(false));
    assert!(
        text.contains("! Forkfile invalid: 3:1: unknown resource"),
        "{text}"
    );
    assert!(
        text.contains("api") && text.contains("running"),
        "a live pod must stay running under an invalid Forkfile: {text}"
    );

    // A broken row is one `!` line and one remedy: no `✗` sub-rows, no fabricated `orphaned`.
    let missing = reply(json!({
        "worlds": [{
            "project": "/home/me/demo/.forks/feat-auth",
            "path": "/home/me/demo/.forks/feat-auth",
            "world": "feat-auth--demo", "fork": "feat-auth",
            "url": "http://feat-auth--demo.localhost",
            "state": "broken", "alive": false, "booting": false,
            "lineage": ["demo"],
            "problem": "checkout missing — run `slipfork drop feat-auth`, or run `slipfork gc` to delete the gone-checkout worlds it can (preview with `--dry-run`)",
            "services": [
                { "id": "api", "kind": "service", "running": true },
                { "id": "worker", "kind": "service", "running": true, "orphaned": true }
            ]
        }]
    }));
    let text = status::render(&missing, &Options::new(false).with_home(home.clone()));
    assert_eq!(
        text.lines().count(),
        2,
        "one header plus one problem: {text}"
    );
    assert!(
        text.contains("! checkout missing — run `slipfork drop feat-auth`, or run `slipfork gc` to delete the gone-checkout worlds it can (preview with `--dry-run`)"),
        "{text}"
    );
    assert_eq!(text.matches("checkout missing").count(), 1, "{text}");
    assert!(
        !text.contains("api") && !text.contains("orphaned"),
        "{text}"
    );
    let coloured = status::render(&missing, &Options::new(true).with_home(home));
    assert!(coloured.contains("\u{1b}[31m✗\u{1b}[0m"), "{coloured}");
    assert!(coloured.contains("\u{1b}[31m! checkout"), "{coloured}");

    // The wire owner stamps exactly one remedy; the renderer prints it verbatim.
    assert_eq!(
        slipfork::ps::with_remedy(
            "checkout `/home/me/demo/.forks/feat-auth` is missing",
            Some("feat-auth"),
            "feat-auth--demo"
        ),
        "checkout `/home/me/demo/.forks/feat-auth` is missing — run `slipfork drop feat-auth`, or run `slipfork gc` to delete the gone-checkout worlds it can (preview with `--dry-run`)"
    );
    assert_eq!(
        slipfork::ps::with_remedy(
            "checkout missing — run `slipfork drop feat-auth`, or run `slipfork gc` to delete the gone-checkout worlds it can (preview with `--dry-run`)",
            Some("feat-auth"),
            "feat-auth--demo"
        ),
        "checkout missing — run `slipfork drop feat-auth`, or run `slipfork gc` to delete the gone-checkout worlds it can (preview with `--dry-run`)",
        "an embedded remedy is never doubled"
    );
    assert_eq!(
        slipfork::ps::with_remedy("ledger and disk disagree", None, "demo"),
        "ledger and disk disagree — restore it or run `slipfork drop demo`"
    );
    assert!(
        !slipfork::ps::with_remedy("ledger and disk disagree", None, "demo")
            .contains("slipfork gc"),
        "a problem that is not a missing checkout never names gc"
    );
    let uncommitted = slipfork::ps::with_remedy(
        "checkout `/home/me/demo/.forks/feat-auth` holds uncommitted work",
        Some("feat-auth"),
        "feat-auth--demo",
    );
    assert_eq!(
        uncommitted,
        "checkout `/home/me/demo/.forks/feat-auth` holds uncommitted work — run `slipfork drop feat-auth`"
    );
    assert!(!uncommitted.contains("slipfork gc"), "{uncommitted}");
    let bare = reply(json!({
        "worlds": [{
            "project": "/home/me/demo/.forks/feat-auth",
            "path": "/home/me/demo/.forks/feat-auth",
            "world": "feat-auth--demo", "fork": "feat-auth",
            "url": "http://feat-auth--demo.localhost",
            "state": "broken", "alive": false, "booting": false,
            "problem": "checkout `/home/me/demo/.forks/feat-auth` is missing — run `slipfork drop feat-auth`, or run `slipfork gc` to delete the gone-checkout worlds it can (preview with `--dry-run`)",
            "services": []
        }]
    }));
    let text = status::render(&bare, &Options::new(false));
    assert!(
        text.contains(
            "! checkout `/home/me/demo/.forks/feat-auth` is missing — run `slipfork drop feat-auth`, or run `slipfork gc` to delete the gone-checkout worlds it can (preview with `--dry-run`)"
        ),
        "{text}"
    );
    assert_eq!(text.matches("slipfork drop").count(), 1, "{text}");

    let value = serde_json::to_value(&stopped).expect("ps reply serializes");
    assert_eq!(value["worlds"][0]["forks"][0]["state"], "stopped");
    assert_eq!(value["worlds"][0]["forks"][0]["lineage"][0], "demo");
    assert_eq!(
        value["worlds"][0]["services"][0]["running"], true,
        "JSON keeps the live service"
    );
    assert!(
        value["worlds"][0].get("problem").is_none(),
        "an absent problem stays out of the wire"
    );
    assert!(
        !serde_json::to_string(&stopped)
            .expect("serialize")
            .contains('\u{1b}')
    );
}

#[test]
fn a_stopped_fork_renders_after_every_live_world_tree() {
    let reply = reply(json!({
        "worlds": [{
            "project": "/home/me/demo", "path": "/home/me/demo", "world": "demo",
            "url": "http://demo.localhost", "supervisor_pid": 11, "alive": true,
            "booting": false,
            "services": [
                { "id": "api", "kind": "service", "running": true, "port": 8000,
                  "routes": [{ "prefix": "/api", "port": 8000, "mode": "preserve" }] },
                { "id": "worker", "kind": "service", "running": true }
            ],
            "forks": [{
                "project": "/home/me/demo/.forks/tralala",
                "path": "/home/me/demo/.forks/tralala",
                "world": "tralala--demo",
                "fork": "tralala",
                "url": "http://tralala--demo.localhost",
                "state": "stopped", "alive": false, "booting": false,
                "services": []
            }, {
                "project": "/home/me/demo/.forks/feat-auth",
                "path": "/home/me/demo/.forks/feat-auth",
                "world": "feat-auth--demo",
                "fork": "feat-auth",
                "url": "http://feat-auth--demo.localhost",
                "supervisor_pid": 12, "alive": true, "booting": false,
                "services": [{ "id": "api", "kind": "service", "running": true, "port": 8000,
                               "routes": [{ "prefix": "/api", "port": 8000, "mode": "preserve" }] }]
            }]
        }]
    }));
    let text = status::render(
        &reply,
        &Options::new(false).with_home(Some(PathBuf::from("/home/me"))),
    );
    let expected = concat!(
        "● demo       ~/demo\n",
        "  ├─ http://demo.localhost\n",
        "  │  └─ /api  ->  api  running\n",
        "  └─ support\n",
        "     └─ service  worker  running\n",
        "\n",
        "● feat-auth  ~/demo/.forks/feat-auth\n",
        "  └─ http://feat-auth--demo.localhost\n",
        "     └─ /api  ->  api  running\n",
        "\n",
        "○ tralala    ~/demo/.forks/tralala    stopped\n"
    );
    assert_eq!(text, expected);
    assert!(
        text.find("● feat-auth").unwrap() < text.find("○ tralala").unwrap(),
        "a live fork never renders below a stopped one:\n{text}"
    );
}

#[test]
fn a_down_root_still_scopes_running_forks_and_stopped_siblings_from_disk() {
    let root = host_scratch("status-scope-down", &[]);
    let demo = root.join("demo");
    let forks = demo.join(".forks");
    // A copied plain checkout is a real fork; a name `ForkName::parse` rejects is ignored.
    for (path, name) in [
        (&demo, "demo"),
        (&forks.join("youpi"), "youpi"),
        (&forks.join("feat-auth"), "feat-auth"),
        (&forks.join("Junk dir"), "junk"),
    ] {
        fs::create_dir_all(path).expect("create the lab project");
        fs::write(
            path.join("Forkfile"),
            format!("# forkfile: 0.1\n# {name}\n"),
        )
        .expect("write the lab Forkfile");
    }
    fs::create_dir_all(demo.join(".slipfork")).expect("create the root record directory");

    // The daemon is running the fork only: the root world was `down`, so its row is absent.
    let fork_path = forks.join("feat-auth");
    let live = reply(json!({
        "worlds": [{
            "project": fork_path,
            "path": fork_path,
            "world": "feat-auth--demo",
            "fork": "feat-auth",
            "url": "http://feat-auth--demo.localhost",
            "started_at_ms": 42,
            "supervisor_pid": 77,
            "alive": true,
            "booting": false,
            "services": [{
                "id": "api", "kind": "service", "running": true,
                "routes": [{ "prefix": "/", "port": 8000, "mode": "preserve" }]
            }]
        }]
    }));
    let options = Options::new(false).with_home(Some(root.to_path_buf()));

    // The project root shows the stopped root and the live fork; a copied plain checkout under
    // `.forks` is a real stopped fork, while an invalid name is never treated as one.
    let scoped = status::scope(&live, &slipfork_world::ProjectScope::resolve(&demo));
    assert_eq!(
        scoped.worlds.len(),
        1,
        "one canonical project root: {scoped:?}"
    );
    assert_eq!(
        scoped.worlds[0].state,
        slipfork::ps::PsWorldState::Stopped,
        "the down root renders stopped"
    );
    assert_eq!(scoped.worlds[0].world, "demo");
    assert_eq!(scoped.worlds[0].forks.len(), 2);
    assert!(
        scoped.worlds[0]
            .forks
            .iter()
            .any(|fork| fork.fork.as_deref() == Some("feat-auth")),
        "the live fork stays a row: {scoped:?}"
    );
    let stopped_fork = scoped.worlds[0]
        .forks
        .iter()
        .find(|fork| fork.fork.as_deref() == Some("youpi"))
        .expect("a copied plain checkout is a stopped fork row");
    assert_eq!(
        stopped_fork.state,
        slipfork::ps::PsWorldState::Stopped,
        "a disk-only fork is a stopped ledger row"
    );
    assert_eq!(
        stopped_fork.lineage,
        vec!["demo".to_owned()],
        "a flat .forks checkout is a child of the root world"
    );
    let text = status::render(&scoped, &options);
    assert!(text.contains("○ demo"), "{text}");
    assert!(text.contains("● feat-auth"), "{text}");
    assert!(
        text.contains("○ youpi"),
        "a plain copied checkout renders as a stopped fork: {text}"
    );
    assert!(
        !text.contains("Junk dir"),
        "a directory whose name is not a fork must not pose as one: {text}"
    );
    assert_eq!(text.matches("○ demo").count(), 1, "{text}");
    assert_eq!(text.matches("● feat-auth").count(), 1, "{text}");
    assert!(!text.contains('\u{1b}'), "{text}");

    // A cwd inside a stopped checkout (a real directory on disk) scopes to that one grey
    // (`meta`) row.
    let inside = status::scope(
        &live,
        &slipfork_world::ProjectScope::resolve(&forks.join("youpi")),
    );
    assert_eq!(inside.worlds.len(), 1);
    assert_eq!(inside.worlds[0].state, slipfork::ps::PsWorldState::Stopped);
    assert_eq!(inside.worlds[0].fork.as_deref(), Some("youpi"));
    assert_eq!(inside.worlds[0].world, "youpi--demo");
    // The fork-scoped `ps` has no parent header, so its row names the canonical world id.
    let fork_options = options.clone().with_world_ids(true);
    let text = status::render(&inside, &fork_options);
    assert!(
        text.contains("○ youpi--demo  ") && !text.contains("feat-auth"),
        "{text}"
    );

    // A cwd deep inside the running fork still scopes strictly to that fork.
    let running = status::scope(
        &live,
        &slipfork_world::ProjectScope::resolve(&fork_path.join("src")),
    );
    assert_eq!(running.worlds.len(), 1);
    assert_eq!(running.worlds[0].state, slipfork::ps::PsWorldState::Live);
    let text = status::render(&running, &fork_options);
    assert!(
        text.contains("● feat-auth--demo  ")
            && !text.contains("● demo")
            && !text.contains("○ demo"),
        "{text}"
    );
}

/// A stopped postgres row prints `stopped` (never `failed`) and its databases as grey children;
/// the other resources and routed domains of a stopped world print nothing.
#[test]
fn a_stopped_postgres_row_names_its_databases_and_never_fails() {
    let stopped = reply(json!({
        "worlds": [{
            "project": "/home/me/demo", "path": "/home/me/demo", "world": "demo",
            "url": "http://demo.localhost", "state": "stopped", "alive": false, "booting": false,
            "services": [
                { "id": "pg", "kind": "postgres", "running": false, "port": 5432, "version": "18",
                  "databases": ["app_db", "audit_db"] },
                { "id": "cache", "kind": "valkey", "running": false, "port": 6379, "version": "7" },
                { "id": "api", "kind": "service", "running": false, "port": 8000,
                  "routes": [{ "prefix": "/api", "port": 8000, "mode": "preserve" }] }
            ]
        }]
    }));
    let home = Some(PathBuf::from("/home/me"));
    let plain = status::render(&stopped, &Options::new(false).with_home(home.clone()));
    assert_eq!(
        plain,
        concat!(
            "○ demo  ~/demo  stopped\n",
            "  └─ support\n",
            "     └─ postgres 18  pg  stopped\n",
            "        ├─ app_db\n",
            "        └─ audit_db\n"
        )
    );
    assert!(
        !plain.contains(ANSI),
        "plain renders emit zero ANSI: {plain}"
    );
    let coloured = status::render(&stopped, &Options::new(true).with_home(home));
    assert!(
        coloured.contains("\u{1b}[33mstopped\u{1b}[0m"),
        "{coloured}"
    );
    assert!(
        coloured.contains("\u{1b}[38;5;244mapp_db\u{1b}[0m"),
        "the database child is grey (`meta`): {coloured}"
    );
    assert!(
        !coloured.contains("failed"),
        "a stopped postgres is never `failed`: {coloured}"
    );
    let value = serde_json::to_value(&stopped).expect("ps reply serializes");
    assert_eq!(
        value["worlds"][0]["services"][0]["databases"],
        json!(["app_db", "audit_db"])
    );
    assert!(value["worlds"][0]["services"][1].get("databases").is_none());
}

/// An implicit `image ghost` with no `./ghost` folder: the one refusal the tests below render.
const GHOST_FORKFILE: &str = "# forkfile: 0.1\n\nimage ghost {\n  service ghost {\n    run: sh -c 'exec sleep 600'\n  }\n}\n";

/// The real `compile_in` refusal line (`Forkfile:L:C: msg` plus its `next:` remedy) for `project`.
fn ghost_refusal(project: &Path) -> String {
    match slipfork_forkfile::compile_in(GHOST_FORKFILE, project) {
        Ok(_) => panic!("an implicit image with no folder must refuse"),
        Err(diagnostics) => diagnostics.refusal_line(),
    }
}

/// #239: a refusal's `next:` remedy prints as one indented row directly under its `!` row, never
/// flush-left, in both the stopped and the live shape, with zero ANSI in plain mode.
#[test]
fn a_refusal_remedy_prints_as_an_indented_next_row_under_its_bang() {
    let root = host_scratch("status-refusal-next", &[]);
    let refusal = ghost_refusal(&root);
    assert_eq!(
        refusal,
        "Forkfile:3:7: image `ghost` has no folder `./ghost`\nnext: create ./ghost, or name the folder: image ghost <dir> {"
    );
    let home = Options::new(false).with_home(Some(PathBuf::from("/home/me")));
    let stopped = reply(json!({
        "worlds": [{
            "project": "/home/me/demo", "path": "/home/me/demo", "world": "demo",
            "url": "http://demo.localhost", "state": "stopped", "alive": false, "booting": false,
            "problem": refusal.as_str(), "services": []
        }]
    }));
    let plain = status::render(&stopped, &home);
    assert_eq!(
        plain,
        "○ demo  ~/demo  stopped\n! Forkfile:3:7: image `ghost` has no folder `./ghost`\n  next: create ./ghost, or name the folder: image ghost <dir> {\n"
    );
    let live = reply(json!({
        "worlds": [{
            "project": "/home/me/demo", "path": "/home/me/demo", "world": "demo",
            "url": "http://demo.localhost", "supervisor_pid": 11, "alive": true,
            "booting": false, "problem": refusal.as_str(), "services": []
        }]
    }));
    let shown = status::render(&live, &home);
    assert!(
        shown.contains(
            "\n! Forkfile:3:7: image `ghost` has no folder `./ghost`\n  next: create ./ghost, or name the folder: image ghost <dir> {\n"
        ),
        "the live `!` row keeps its indented remedy under it: {shown}"
    );
    for text in [&plain, &shown] {
        assert!(
            !text.contains('\u{1b}'),
            "plain status is ANSI-free: {text:?}"
        );
        assert!(
            text.lines().all(|line| !line.starts_with("next:")),
            "no `next:` row is flush-left: {text}"
        );
    }
}

/// #239: a refusal beside an unlistable `.forks` merges into one `!` problem whose remedy keeps its
/// own indented `next:` row, never a flush-left tail after the `; ` join. The blocker is a real file.
#[test]
fn a_refusal_beside_an_unlistable_forks_keeps_its_remedy_on_its_own_row() {
    let root = host_scratch("status-refusal-scope", &[]);
    let demo = root.join("demo");
    fs::create_dir_all(&demo).expect("create the lab project");
    fs::write(demo.join("Forkfile"), GHOST_FORKFILE).expect("write the Forkfile");
    fs::write(demo.join(".forks"), "not a directory").expect("write the blocking file");
    let refusal = ghost_refusal(&demo);
    let project = demo.display().to_string();
    let live = reply(json!({
        "worlds": [{
            "project": project.as_str(), "path": project.as_str(), "world": "demo",
            "url": "http://demo.localhost", "supervisor_pid": 11, "alive": true,
            "booting": false, "problem": refusal.as_str(), "services": []
        }]
    }));
    let scope = slipfork_world::ProjectScope::resolve(&demo);
    let shown = status::render(&status::scope(&live, &scope), &Options::new(false));
    let lines: Vec<&str> = shown.lines().collect();
    let bang = lines.iter().position(|line| {
        line.starts_with("! Forkfile:3:7: image `ghost` has no folder `./ghost`; ")
    });
    assert!(
        bang.is_some_and(|index| lines.get(index + 1)
            == Some(&"  next: create ./ghost, or name the folder: image ghost <dir> {")),
        "the merged `!` row is followed by its own indented `next:` row: {shown}"
    );
    assert!(
        lines.iter().all(|line| !line.starts_with("next:")),
        "no `next:` row is flush-left: {shown}"
    );
}

/// A stopped world whose `Forkfile` cannot project shows its `○` row and one `!` line, no subtree.
#[test]
fn a_stopped_world_with_an_invalid_forkfile_names_the_problem_without_a_subtree() {
    let stopped = reply(json!({
        "worlds": [{
            "project": "/home/me/demo", "path": "/home/me/demo", "world": "demo",
            "url": "http://demo.localhost", "state": "stopped", "alive": false, "booting": false,
            "problem": "Forkfile invalid: 3:1: unknown resource",
            "services": []
        }]
    }));
    let plain = status::render(
        &stopped,
        &Options::new(false).with_home(Some(PathBuf::from("/home/me"))),
    );
    assert_eq!(
        plain,
        "○ demo  ~/demo  stopped\n! Forkfile invalid: 3:1: unknown resource\n"
    );
}

/// A `.forks` that cannot be listed is a live-world problem: a down root prints no stray `!` line,
/// while the same root running keeps its row. The blocker is a real file, so no mock is involved.
#[test]
fn a_down_root_with_an_unlistable_forks_dir_prints_no_stray_problem() {
    let root = host_scratch("status-scope-unlistable", &[]);
    let demo = root.join("demo");
    fs::create_dir_all(&demo).expect("create the lab project");
    fs::write(demo.join("Forkfile"), "# forkfile: 0.1\n").expect("write the Forkfile");
    fs::write(demo.join(".forks"), "not a directory").expect("write the blocking file");
    let project = demo.display().to_string();
    let world = |state: &str| {
        reply(json!({
            "worlds": [{
                "project": project, "path": project, "world": "demo",
                "url": "http://demo.localhost", "state": state, "alive": false,
                "booting": false, "services": []
            }]
        }))
    };
    let scope = slipfork_world::ProjectScope::resolve(&demo);
    let stopped = status::render(
        &status::scope(&world("stopped"), &scope),
        &Options::new(false),
    );
    assert!(
        !stopped.lines().any(|line| line.starts_with("! ")),
        "a down root prints no stray problem line: {stopped}"
    );
    let live = status::render(&status::scope(&world("live"), &scope), &Options::new(false));
    assert!(
        live.lines().any(|line| line.starts_with("! ")),
        "a live root still names the unlistable `.forks`: {live}"
    );
}
