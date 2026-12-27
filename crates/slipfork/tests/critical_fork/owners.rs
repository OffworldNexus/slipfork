//! Fork journey: the owned paths of a fork are read-only unless the fork was given an identity that
//! owns them (`specs/02` §5, `specs/03` §7.7), and host git never runs what a world planted.
//!
//! Every refusal must be the kernel's read-only or busy answer, never some other failure, and every
//! allowed write must succeed, so a broken lock cannot pass by accident.

use super::*;

/// The owner record of this fixture. `/Forkfile` is the team's, `/src/` is one user's, the schema
/// has two owners, `/.opencode/` is missing on disk, and `CODEOWNERS` itself has no line. `/docs/*` is
/// a wildcard, so nothing is reserved for it at boot: only a new plan can lock what appears there.
/// `/CLAUDE.md` is a tracked link to `/AGENTS.md`.
const CODEOWNERS: &str = "# owners\n/Forkfile @acme/platform\n/src/ @xowap\n/app/db/schema.sql @acme/platform @xowap\n/shared.txt @xowap @acme/platform\n/.opencode/ @acme/platform\n/docs/* @acme/platform\n/AGENTS.md @acme/platform\n/CLAUDE.md @acme/platform\n";

/// The refusals a locked path answers with, as the shell reports them.
const LOCKED: [&str; 2] = ["Read-only file system", "Device or resource busy"];

pub(super) fn body() {
    let lab = owners_lab();
    lab.run(&["up", "--json"]);
    lab.exec(&lab.project, "web", &["true"]);
    no_identity(&lab);
    identities(&lab);
    host_switch_gets_the_lock_back(&lab);
    live_replan(&lab);
}

fn owners_lab() -> ForkLab {
    let lab = ForkLab::with_fixture(
        "owners",
        "owners-fork",
        &[
            ("Forkfile", PLAIN_FORKFILE, None),
            (".github/CODEOWNERS", CODEOWNERS, None),
            ("src/a.py", "print('a')\n", None),
            ("app/db/schema.sql", "create table t();\n", None),
            ("shared.txt", "shared\n", None),
            ("AGENTS.md", "agents\n", None),
            ("marker.txt", "free\n", None),
        ],
        "feat-owners",
    );
    std::os::unix::fs::symlink("AGENTS.md", lab.project.join("CLAUDE.md"))
        .expect("link CLAUDE.md to AGENTS.md");
    let git = require_tool("git");
    git_in(&lab.project, &git, &["add", "--", "CLAUDE.md"]);
    git_in(&lab.project, &git, &["commit", "-q", "-m", "link"]);
    lab
}

/// A fork with no identity: every owned path is read-only, and the lock covers each way of writing,
/// replacing, deleting and creating in it.
fn no_identity(lab: &ForkLab) {
    let fork = fork(lab, "feat-none", &[]);
    let refused = [
        "echo x >> /project/Forkfile",
        "echo x > /project/new && mv /project/new /project/Forkfile",
        "rm /project/Forkfile",
        "touch /project/src/new.py",
        "echo x >> /project/src/a.py",
        "echo x >> /project/shared.txt",
        "rm /project/shared.txt",
        "echo x > /project/new && mv /project/new /project/shared.txt",
        "rm /project/CLAUDE.md",
        "ln -sfn marker.txt /project/CLAUDE.md",
        "echo x > /project/new && mv /project/new /project/CLAUDE.md",
        "echo x > /project/CLAUDE.md",
        "echo x >> /project/app/db/schema.sql",
        "touch /project/.opencode/x",
        "echo '* @xowap' >> /project/.github/CODEOWNERS",
        "touch /project/.git/hooks/post-checkout",
        "echo /project > /project/.git/commondir",
        "echo '[core] fsmonitor = /bin/true' >> /project/.git/config",
        "mv /project/app/db /project/app/db2 && mkdir /project/app/db",
        "mv /project/app /project/app2",
    ];
    for script in refused {
        assert_locked(lab, &fork, script);
    }
    assert_eq!(
        lab.exec(&fork, "web", &["cat", "/project/app/db/schema.sql"]),
        "create table t();",
        "a refused `mv` must leave the owned folder where it was"
    );
    allowed(lab, &fork, "echo ok > /project/marker.txt");
    assert!(
        !fork.join(".opencode").join("x").exists(),
        "a refused write must not leave its file in the reserved folder"
    );
    assert_eq!(
        fs::read_to_string(fork.join("Forkfile")).expect("read the fork Forkfile"),
        PLAIN_FORKFILE,
        "refused writes must leave the owned Forkfile unchanged"
    );
    assert_eq!(
        fs::read_link(fork.join("CLAUDE.md")).expect("CLAUDE.md is still a link"),
        Path::new("AGENTS.md"),
        "refused writes must leave the owned link pointing where it did"
    );
}

/// Identities unlock exactly what their rules name, and nothing else; a path with two owners opens
/// for either of them; `status --json` names the identities the fork was given.
fn identities(lab: &ForkLab) {
    let user = fork(lab, "feat-xowap", &["--as", "@xowap"]);
    assert_eq!(
        fs::read_to_string(user.join("Forkfile")).expect("read the fork Forkfile"),
        PLAIN_FORKFILE,
        "a new fork starts with the Forkfile it was copied from"
    );
    for script in [
        "echo x >> /project/src/a.py",
        "touch /project/src/new.py",
        "echo x >> /project/shared.txt",
        "echo x >> /project/app/db/schema.sql",
    ] {
        allowed(lab, &user, script);
    }
    for script in [
        "echo x >> /project/Forkfile",
        "echo '* @xowap' >> /project/.github/CODEOWNERS",
        "echo x >> /project/.git/config",
    ] {
        assert_locked(lab, &user, script);
    }
    assert_identities(lab, &user, "feat-xowap", &["@xowap"]);

    let both = fork(lab, "feat-both", &["--as", "@xowap,@acme/platform"]);
    for script in [
        "touch /project/Forkfile",
        "mkdir -p /project/.opencode && touch /project/.opencode/x",
        "echo x >> /project/src/a.py",
        "echo x >> /project/shared.txt",
    ] {
        allowed(lab, &both, script);
    }
    assert_locked(lab, &both, "echo '* @xowap' >> /project/.github/CODEOWNERS");
    assert_identities(lab, &both, "feat-both", &["@xowap", "@acme/platform"]);

    let other = fork(lab, "feat-other", &["--as", "@someone"]);
    for script in [
        "echo x >> /project/Forkfile",
        "echo x >> /project/src/a.py",
        "echo x >> /project/shared.txt",
    ] {
        assert_locked(lab, &other, script);
    }
}

/// A host `git switch` replaces the locked `Forkfile`; the lock is bound again within a few ticks,
/// the pod sees the new content, and it still cannot write it. A hook or `core.*` setting the world
/// planted in `.git` is refused, so host git never has one to run.
fn host_switch_gets_the_lock_back(lab: &ForkLab) {
    let git = require_tool("git");
    git_in(&lab.project, &git, &["switch", "-c", "alt"]);
    fs::write(
        lab.project.join("Forkfile"),
        format!("{PLAIN_FORKFILE}# alt\n"),
    )
    .expect("edit the alternate Forkfile");
    git_in(&lab.project, &git, &["commit", "-q", "-am", "alt"]);
    git_in(&lab.project, &git, &["switch", "-q", "-"]);

    let fork = fork(lab, "feat-switch", &[]);
    git_in(&fork, &git, &["switch", "-q", "alt"]);
    assert!(
        wait_until(
            || {
                lab.run_in(&fork, &["exec", "web", "--", "cat", "/project/Forkfile"])
                    .stdout
                    .windows(4)
                    .any(|window| window == b"# al")
            },
            Duration::from_secs(10),
        ),
        "the pod must see the switched Forkfile"
    );
    assert!(
        wait_until(
            || !attempt(lab, &fork, "test -w /project/Forkfile")
                .status
                .success(),
            Duration::from_secs(10),
        ),
        "the lock on Forkfile must come back after the host switch"
    );
    assert_locked(lab, &fork, "echo x >> /project/Forkfile");
    assert_eq!(
        fs::read_to_string(fork.join("Forkfile")).expect("read the switched Forkfile"),
        format!("{PLAIN_FORKFILE}# alt\n"),
        "refused writes must leave the switched Forkfile as git wrote it"
    );
    let ran = lab.root.join("planted-ran");
    assert_locked(
        lab,
        &fork,
        &format!(
            "printf '#!/bin/sh\\ntouch {}\\n' > /project/.git/hooks/post-checkout && chmod +x /project/.git/hooks/post-checkout",
            ran.display()
        ),
    );
    assert_locked(
        lab,
        &fork,
        &format!(
            "echo '[core] fsmonitor = touch {}' >> /project/.git/config",
            ran.display()
        ),
    );
    git_in(&fork, &git, &["status", "--porcelain"]);
    git_in(&fork, &git, &["switch", "-q", "-"]);
    assert!(
        !ran.exists(),
        "host git must never run what a pod tried to write into .git"
    );
}

/// A file the host adds to an owned folder after the fork booted is writable until `restart` sends
/// the fork's new plan to the running world, which locks it at once.
fn live_replan(lab: &ForkLab) {
    let fork = fork(lab, "feat-replan", &[]);
    fs::create_dir_all(fork.join("docs")).expect("the host adds an owned folder");
    fs::write(fork.join("docs/api.md"), "api\n").expect("the host adds an owned file");
    allowed(lab, &fork, "echo open > /project/docs/api.md");
    let restarted = lab.run_in(&fork, &["restart"]);
    assert!(
        restarted.status.success(),
        "restart must send the new plan: {}",
        stderr(&restarted)
    );
    assert_locked(lab, &fork, "echo x >> /project/docs/api.md");
    assert_locked(lab, &fork, "touch /project/docs/new.md");
}

/// Forks the lab's checkout as `name`, with the identities `flags` gives, and returns its folder.
fn fork(lab: &ForkLab, name: &str, flags: &[&str]) -> PathBuf {
    let mut args = vec!["fork", name];
    args.extend_from_slice(flags);
    args.push("--json");
    let output = lab.run(&args);
    assert!(
        output.status.success(),
        "fork {name} {flags:?} failed: {}",
        stderr(&output)
    );
    lab.project.join(".forks").join(name)
}

fn attempt(lab: &ForkLab, fork: &Path, script: &str) -> Output {
    lab.run_in(fork, &["exec", "web", "--", "sh", "-c", script])
}

pub(super) fn allowed(lab: &ForkLab, fork: &Path, script: &str) {
    let output = attempt(lab, fork, script);
    assert!(
        output.status.success(),
        "`{script}` must be allowed: {}\nstatus problem: {}\nfork Forkfile: {:?}\nroot Forkfile: {:?}",
        stderr(&output),
        problem(lab, fork),
        fs::read_to_string(fork.join("Forkfile")),
        fs::read_to_string(lab.project.join("Forkfile"))
    );
}

/// The problem `status --json` reports for the fork at `fork`, which names why its world plan does
/// not load; `none` when it reports none.
fn problem(lab: &ForkLab, fork: &Path) -> String {
    let name = fork
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default();
    let output = lab.run_in(fork, &["status", "--json"]);
    let reply = String::from_utf8_lossy(&output.stdout)
        .lines()
        .rev()
        .find_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .unwrap_or(serde_json::Value::Null);
    find_fork(&reply, name)
        .and_then(|found| found["problem"].as_str())
        .unwrap_or("none")
        .to_owned()
}

pub(super) fn assert_locked(lab: &ForkLab, fork: &Path, script: &str) {
    let output = attempt(lab, fork, script);
    let message = stderr(&output);
    assert!(
        !output.status.success(),
        "`{script}` must be refused in a locked fork"
    );
    assert!(
        LOCKED.iter().any(|word| message.contains(word)),
        "`{script}` in {} must be refused by the lock, not by something else: {message}\nstatus problem: {}\nfork Forkfile: {:?}",
        fork.display(),
        problem(lab, fork),
        fs::read_to_string(fork.join("Forkfile"))
    );
}

fn assert_identities(lab: &ForkLab, fork: &Path, name: &str, expected: &[&str]) {
    let output = lab.run_in(fork, &["status", "--json"]);
    let reply = lab.json(&output, "status --json");
    let found = find_fork(&reply, name)
        .unwrap_or_else(|| panic!("status --json must name `{name}`: {reply}"));
    let identities: Vec<&str> = found["identities"]
        .as_array()
        .expect("the identities of a fork are an array")
        .iter()
        .filter_map(serde_json::Value::as_str)
        .collect();
    assert_eq!(identities, expected, "identities of `{name}`: {reply}");
}

/// The first object in `value` named `name` that carries an `identities` array.
fn find_fork<'a>(value: &'a serde_json::Value, name: &str) -> Option<&'a serde_json::Value> {
    match value {
        serde_json::Value::Object(map) => {
            if map.get("fork").and_then(serde_json::Value::as_str) == Some(name)
                && map.contains_key("identities")
            {
                return Some(value);
            }
            map.values().find_map(|child| find_fork(child, name))
        }
        serde_json::Value::Array(items) => items.iter().find_map(|child| find_fork(child, name)),
        _ => None,
    }
}

fn git_in(directory: &Path, git: &Path, args: &[&str]) {
    let status = Command::new(git)
        .arg("-C")
        .arg(directory)
        .args(args)
        .status()
        .expect("run git");
    assert!(
        status.success(),
        "git {args:?} failed in {}",
        directory.display()
    );
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}
