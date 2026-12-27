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

/// The fixture's Forkfile: the plain one, plus a `before-start when changed(marker.txt)` setup step that
/// writes the owned `shared.txt` only while `marker.txt` says `setup-lock`. It reruns whenever the marker
/// changes, so a boot fails on the lock exactly when a test asks, and never on the root's first boot.
const OWNERS_FORKFILE: &str = "# forkfile: 0.1\nimage app from python:3.13-slim {\n  service web {\n    before-start when changed(marker.txt) {\n      sh -c \"if grep -q setup-lock /project/marker.txt; then echo x >> /project/shared.txt; fi\"\n    }\n    run: python3 -m http.server 8000\n  }\n}\n";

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
    owners_verb(&lab);
    setup_hook_hint(&lab);
    codeowners_placeholder(&lab);
}

/// `slipfork owners` answers for the host's own writes, which the pod locks never stop: a planted
/// owned change is refused with every owner named, a file the host makes in a folder that is fully
/// owned is refused, and a dangling link or a folder holding an owned file is refused too. An unowned
/// path, a fork that changed nothing, and the root checkout are allowed.
fn owners_verb(lab: &ForkLab) {
    let git = require_tool("git");
    let fork = fork(lab, "feat-verb", &[]);
    git_in(&fork, &git, &["rev-parse", "--verify", "-q", "alt"]);
    let clean = lab.run_in(&fork, &["owners"]);
    assert!(
        clean.status.success(),
        "a fork that changed nothing is allowed, although the parent keeps an `alt` branch with an owned change: {}",
        stderr(&clean)
    );

    fs::write(fork.join("shared.txt"), "planted\n").expect("the host plants an owned change");
    let listed = lab.run_in(&fork, &["owners", "shared.txt"]);
    assert_eq!(
        listed.status.code(),
        Some(1),
        "a planted owned change must be refused: {}",
        stderr(&listed)
    );
    let shown = format!(
        "{}{}",
        String::from_utf8_lossy(&listed.stdout),
        stderr(&listed)
    );
    assert!(
        shown.contains("shared.txt"),
        "the refusal names the path: {shown}"
    );
    assert!(
        stderr(&listed).contains("@xowap or @acme/platform"),
        "the refusal names every owner: {}",
        stderr(&listed)
    );

    let json = lab.run_in(&fork, &["owners", "--json", "shared.txt"]);
    assert_eq!(json.status.code(), Some(1), "the JSON refusal exits 1");
    let reply: serde_json::Value =
        serde_json::from_slice(&json.stdout).expect("the refusal is one JSON object on stdout");
    assert_eq!(
        reply["error"]["code"], "owned-path",
        "the refusal names its code: {reply}"
    );

    let marker = lab.run_in(&fork, &["owners", "--json", "marker.txt"]);
    assert!(
        marker.status.success(),
        "an unowned path is allowed in JSON: {}",
        stderr(&marker)
    );
    let reply: serde_json::Value =
        serde_json::from_slice(&marker.stdout).expect("the answer is one JSON object on stdout");
    assert_eq!(
        reply["fork"], "feat-verb",
        "the answer names the fork: {reply}"
    );
    assert_eq!(
        reply["identities"],
        serde_json::json!([]),
        "a fork with no identity holds none: {reply}"
    );
    assert_eq!(
        reply["paths"],
        serde_json::json!([{"path": "marker.txt", "owners": [], "writable": true}]),
        "the answer lists the path with its owners and writability: {reply}"
    );

    fs::create_dir_all(fork.join("docs")).expect("the host adds a folder that is fully owned");
    fs::write(fork.join("docs/new.md"), "new\n").expect("the host adds a file in it");
    let created = lab.run_in(&fork, &["owners", "docs/new.md"]);
    assert_eq!(
        created.status.code(),
        Some(1),
        "a file in a fully owned folder is refused: {}",
        stderr(&created)
    );
    assert!(
        stderr(&created).contains("@acme/platform"),
        "the owner of /docs/* is named: {}",
        stderr(&created)
    );
    let folder = lab.run_in(&fork, &["owners", "docs"]);
    assert_eq!(
        folder.status.code(),
        Some(1),
        "a folder holding a file the fork cannot change is refused: {}",
        stderr(&folder)
    );

    std::os::unix::fs::symlink("nowhere", fork.join("dangling"))
        .expect("the host plants a dangling link");
    let dangling = lab.run_in(&fork, &["owners", "dangling"]);
    assert_eq!(
        dangling.status.code(),
        Some(1),
        "a dangling link is refused, since what it points to is unknown: {}",
        stderr(&dangling)
    );

    let whole = lab.run_in(&fork, &["owners", "."]);
    assert_eq!(
        whole.status.code(),
        Some(1),
        "the whole checkout holds owned files, so it is refused: {}",
        stderr(&whole)
    );

    let child = lab.run_in(&fork, &["fork", "feat-child", "--json"]);
    assert!(
        !child.status.success(),
        "a fork of a fork with a planted owned change is refused"
    );
    let refusal = format!(
        "{}{}",
        String::from_utf8_lossy(&child.stdout),
        stderr(&child)
    );
    assert!(
        refusal.contains("owned-path"),
        "the fork refusal names its code: {refusal}"
    );

    let all = lab.run_in(&fork, &["owners"]);
    assert_eq!(
        all.status.code(),
        Some(1),
        "checking everything the fork changed refuses it: {}",
        stderr(&all)
    );

    let root = lab.run(&["owners"]);
    assert!(
        root.status.success(),
        "outside a fork every path is allowed: {}",
        stderr(&root)
    );
}

fn owners_lab() -> ForkLab {
    let lab = ForkLab::with_fixture(
        "owners",
        "owners-fork",
        &[
            ("Forkfile", OWNERS_FORKFILE, None),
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
/// replacing, deleting and creating in it. A failing `exec` names the owner, and a change the fork
/// committed on a branch it does not have checked out is still refused by `owners`.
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
        OWNERS_FORKFILE,
        "refused writes must leave the owned Forkfile unchanged"
    );
    assert_eq!(
        fs::read_link(fork.join("CLAUDE.md")).expect("CLAUDE.md is still a link"),
        Path::new("AGENTS.md"),
        "refused writes must leave the owned link pointing where it did"
    );
    exec_hint(lab, &fork);
    side_branch_is_refused(lab, &fork);
}

/// Identities unlock exactly what their rules name, and nothing else; a path with two owners opens
/// for either of them; `status --json` names the identities the fork was given.
fn identities(lab: &ForkLab) {
    let user = fork(lab, "feat-xowap", &["--as", "@xowap"]);
    assert_eq!(
        fs::read_to_string(user.join("Forkfile")).expect("read the fork Forkfile"),
        OWNERS_FORKFILE,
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
        format!("{OWNERS_FORKFILE}# alt\n"),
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
        format!("{OWNERS_FORKFILE}# alt\n"),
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

/// A failed `exec` that prints a locked file's error names the owner and the identity the fork lacks,
/// on stderr. Under `--json` that hint is not printed.
fn exec_hint(lab: &ForkLab, fork: &Path) {
    let output = attempt(lab, fork, "echo x >> /project/shared.txt");
    assert!(
        !output.status.success(),
        "a write to a locked file must fail"
    );
    let message = stderr(&output);
    assert!(
        message.contains(
            "shared.txt belongs to @xowap or @acme/platform, and this fork does not have that identity"
        ),
        "the failed exec names the owner: {message}"
    );
    assert!(
        message.contains("--as @xowap"),
        "the failed exec names the remedy: {message}"
    );
    let quiet = lab.run_in(
        fork,
        &[
            "exec",
            "--json",
            "web",
            "--",
            "sh",
            "-c",
            "echo x >> /project/shared.txt",
        ],
    );
    assert!(
        !quiet.status.success(),
        "the locked write still fails under --json"
    );
    assert!(
        !stderr(&quiet).contains("belongs to"),
        "exec --json prints no owner hint: {}",
        stderr(&quiet)
    );
}

/// A change this fork committed on a branch it does not have checked out is still the fork's, so
/// `slipfork owners` refuses it and names the path.
fn side_branch_is_refused(lab: &ForkLab, fork: &Path) {
    let git = require_tool("git");
    git_in(fork, &git, &["checkout", "-q", "-b", "side"]);
    fs::write(fork.join("shared.txt"), "side\n").expect("the side branch edits an owned file");
    git_in(fork, &git, &["commit", "-q", "-am", "side"]);
    git_in(fork, &git, &["checkout", "-q", "-"]);
    let refused = lab.run_in(fork, &["owners"]);
    assert_eq!(
        refused.status.code(),
        Some(1),
        "a committed owned change on another branch is refused: {}",
        stderr(&refused)
    );
    assert!(
        stderr(&refused).contains("shared.txt"),
        "the refusal names the committed path: {}",
        stderr(&refused)
    );
}

/// A `before-start` hook that writes a locked file fails the boot. The failed row names the owner the
/// fork lacks, and its `next:` line gives the remedy.
fn setup_hook_hint(lab: &ForkLab) {
    let fork = lab.project.join(".forks").join("feat-none");
    fs::write(fork.join("marker.txt"), "setup-lock\n").expect("the host marks the boot");
    let restarted = lab.run_in(&fork, &["restart"]);
    let shown = format!(
        "{}{}",
        String::from_utf8_lossy(&restarted.stdout),
        stderr(&restarted)
    );
    assert!(
        !restarted.status.success(),
        "a hook that writes a locked file must fail the restart: {shown}"
    );
    assert!(
        shown.contains(
            "shared.txt belongs to @xowap or @acme/platform, and this fork does not have that identity"
        ),
        "the failed hook names the owner: {shown}"
    );
    assert!(
        shown.contains("next: stop here;") && shown.contains("--as @xowap"),
        "the failed hook gives the remedy: {shown}"
    );
}

/// A project whose `CODEOWNERS` moved from `.github/` to the root reserves `.github/CODEOWNERS` in every
/// fork as an empty folder. Git lists no empty folder, so the fork stays clean for `git status`, `git
/// add -A` and `drop`; the place stays locked across `down` and `up`; and an owned empty folder does too.
fn codeowners_placeholder(lab: &ForkLab) {
    let git = require_tool("git");
    git_in(
        &lab.project,
        &git,
        &["mv", ".github/CODEOWNERS", "CODEOWNERS"],
    );
    git_in(
        &lab.project,
        &git,
        &["commit", "-q", "-m", "codeowners at the root"],
    );

    let fork = fork(lab, "feat-root", &[]);
    assert_eq!(
        git_out(&fork, &git, &["status", "--porcelain"]),
        "",
        "an untouched fork is clean, so drop needs no -f"
    );
    git_in(&fork, &git, &["add", "-A"]);
    assert_eq!(
        git_out(&fork, &git, &["diff", "--cached", "--name-only"]),
        "",
        "git add -A stages no placeholder"
    );
    assert!(
        fork.join(".github/CODEOWNERS").is_dir(),
        "the reserved place is an empty folder"
    );
    assert_placeholder_locks(lab, &fork);

    let down = lab.run_in(&fork, &["down"]);
    assert!(down.status.success(), "down: {}", stderr(&down));
    let up = lab.run_in(&fork, &["up"]);
    assert!(up.status.success(), "up: {}", stderr(&up));
    assert_placeholder_locks(lab, &fork);

    let owners = lab.run_in(&fork, &["owners"]);
    assert!(
        owners.status.success(),
        "owners in an untouched fork is allowed: {}",
        stderr(&owners)
    );
    let dropped = lab.run(&["drop", "feat-root"]);
    assert!(
        dropped.status.success(),
        "drop accepts the untouched fork: {}",
        stderr(&dropped)
    );
}

/// The reserved `CODEOWNERS` folder and an owned empty folder refuse every write, removal and creation.
fn assert_placeholder_locks(lab: &ForkLab, fork: &Path) {
    for script in [
        "rmdir /project/.github/CODEOWNERS",
        "touch /project/.github/CODEOWNERS/x",
        "touch /project/.opencode/x",
    ] {
        assert_locked(lab, fork, script);
    }
}

fn git_out(directory: &Path, git: &Path, args: &[&str]) -> String {
    let output = Command::new(git)
        .arg("-C")
        .arg(directory)
        .args(args)
        .output()
        .expect("run git");
    assert!(
        output.status.success(),
        "git {args:?} failed in {}: {}",
        directory.display(),
        stderr(&output)
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}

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
