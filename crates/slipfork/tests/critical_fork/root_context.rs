//! A root-context image stays cached across a branch switch in the fork.

use super::*;

pub(super) fn body() {
    let _guard = LAB_LOCK.lock().unwrap_or_else(|error| error.into_inner());
    let lab = ForkLab::root_context();

    let up = lab.run(&["up", "--json"]);
    let cold = lab.json(&up, "cold up");
    assert_eq!(
        lab.node_state(&cold, "app").as_deref(),
        Some("built"),
        "the cold `up` must build the root-context image: {cold}"
    );
    // The sealed image is what `COPY . .` wrote: the source is there, VCS and Slipfork state are
    // not. (A default `dev` boot overlays the live checkout at `/code`, so `exec` sees the host
    // `.git`; the image copy below proves the baked tree itself.)
    let baked = lab.image_rootfs("rootctx");
    assert!(
        baked.join("code/app/main.py").is_file(),
        "the built image must carry the copied source: {}",
        baked.display()
    );
    assert!(
        !baked.join("code/.git").exists(),
        "`.git` must never be copied into the image: {}",
        baked.display()
    );
    assert!(
        !baked.join("code/.slipfork").exists(),
        "`.slipfork` must never be copied into the image"
    );
    assert!(
        !baked.join("code/Dockerfile").exists(),
        "the Dockerfile is metadata, never image content"
    );

    // `feat` sits on the same commit as the parent, so only the branch switch rewrites `.git`.
    let fork_started = Instant::now();
    let fork = lab.run(&["fork", "feat", "--json"]);
    let frames = lab.frames(&fork, "fork feat");
    let reply = lab.json(&fork, "fork feat");
    assert_eq!(reply["world"], "feat--rootctx", "{reply}");
    assert!(
        frames.iter().any(|frame| {
            frame["kind"] == "image" && frame["name"] == "app" && frame["state"] == "cached"
        }),
        "a branch switch must adopt the parent's sealed image: {frames:?}"
    );
    for frame in &frames {
        assert_ne!(
            frame["state"], "built",
            "a fork must never rebuild an image: {frame}"
        );
    }
    assert!(
        !frames
            .iter()
            .any(|frame| frame["event"] == "step" && frame["image"] == "app"),
        "a fork must stream zero build steps: {frames:?}"
    );
    println!("measured root-context fork: {:?}", fork_started.elapsed());
    assert_eq!(
        lab.stamp("rootctx")["world_epoch"],
        lab.stamp("feat--rootctx")["world_epoch"],
        "a fork must inherit the parent's `world_epoch`"
    );

    // A duplicate `fork` of the same name must be refused before any progress row.
    let duplicate = lab.run(&["fork", "feat", "--json"]);
    assert_eq!(duplicate.status.code(), Some(1), "{duplicate:?}");
    let duplicate_frames = ForkLab::raw_frames(&duplicate);
    assert!(
        !duplicate_frames
            .iter()
            .any(|frame| frame["event"] == "plan"),
        "a refused fork must emit zero plan rows: {duplicate_frames:?}"
    );
    assert!(
        !String::from_utf8_lossy(&duplicate.stdout).contains("snapshot"),
        "a refused fork must stream no snapshot row: {}",
        String::from_utf8_lossy(&duplicate.stdout)
    );
    let error = duplicate_frames
        .iter()
        .find(|frame| frame["error"].is_object())
        .unwrap_or_else(|| {
            panic!("a refused fork must emit one error object: {duplicate_frames:?}")
        });
    assert_eq!(error["error"]["code"], "fork-exists", "{error}");
    assert!(
        error["error"]["message"]
            .as_str()
            .is_some_and(|message| message.contains("already exists")),
        "{error}"
    );
    assert_eq!(error["error"]["next"], "slipfork drop feat -f", "{error}");

    let duplicate_plain = lab.run(&["fork", "feat"]);
    assert_eq!(
        duplicate_plain.status.code(),
        Some(1),
        "{duplicate_plain:?}"
    );
    let stderr = String::from_utf8_lossy(&duplicate_plain.stderr);
    assert!(
        stderr.contains("error: fork \"feat\" already exists"),
        "{stderr}"
    );
    assert_eq!(
        stderr.matches("next:").count(),
        1,
        "exactly one embedded remedy: {stderr}"
    );
    assert!(stderr.contains("next: slipfork drop feat -f"), "{stderr}");
    assert!(
        duplicate_plain.stdout.is_empty(),
        "a refused fork must write no plan or spinner row: {:?}",
        String::from_utf8_lossy(&duplicate_plain.stdout)
    );

    // The advertised remedy really frees the name, and an unchanged re-fork stays cached.
    let drop = lab.run(&["drop", "feat", "-f", "--json"]);
    let dropped = lab.json(&drop, "drop feat before re-fork");
    assert_eq!(dropped["dropped"], "feat");
    let refork = lab.run(&["fork", "feat", "--json"]);
    let refork_frames = lab.frames(&refork, "re-fork feat");
    let refork_reply = lab.json(&refork, "re-fork feat");
    assert_eq!(refork_reply["world"], "feat--rootctx", "{refork_reply}");
    assert!(
        refork_frames.iter().any(|frame| {
            frame["kind"] == "image" && frame["name"] == "app" && frame["state"] == "cached"
        }),
        "an unchanged re-fork must stay cached: {refork_frames:?}"
    );

    // A genuine copied-source edit on the fork branch still rebuilds.
    let fork_project = lab.project.join(".forks/feat");
    assert!(fork_project.is_dir(), "the fork checkout must exist");
    fs::write(fork_project.join("app/main.py"), "print('feat')\n").expect("edit the fork source");
    let git = require_tool("git");
    for args in [
        &["add", "app/main.py"][..],
        &["commit", "-q", "-m", "fork source edit"][..],
    ] {
        let status = Command::new(&git)
            .arg("-C")
            .arg(&fork_project)
            .args(args)
            .status()
            .expect("run git");
        assert!(status.success(), "git {args:?} failed");
    }
    let down = lab.run_in(&fork_project, &["down"]);
    assert!(
        down.status.success(),
        "{}",
        String::from_utf8_lossy(&down.stderr)
    );
    let rebuilt = lab.run_in(&fork_project, &["up", "--json"]);
    let rebuilt_reply = lab.json(&rebuilt, "fork up after the source edit");
    assert_eq!(
        lab.node_state(&rebuilt_reply, "app").as_deref(),
        Some("built"),
        "a real source edit on the fork branch must rebuild: {rebuilt_reply}"
    );
    let rebuilt_image = lab.image_rootfs("feat--rootctx");
    assert!(
        rebuilt_image.join("code/app/main.py").is_file()
            && !rebuilt_image.join("code/.git").exists(),
        "the rebuilt image must carry the edit and never `.git`: {}",
        rebuilt_image.display()
    );

    // ... and the rebuilt image is cached on the next boot, with no repeated build.
    let down = lab.run_in(&fork_project, &["down"]);
    assert!(
        down.status.success(),
        "{}",
        String::from_utf8_lossy(&down.stderr)
    );
    // One plain (not `--json`) boot reuses the warm path: `NO_COLOR` still renders the human
    // `image … cached` row and must emit zero escape bytes.
    let warm = lab.run_in(&fork_project, &["up"]);
    assert!(
        warm.status.success(),
        "{}",
        String::from_utf8_lossy(&warm.stderr)
    );
    let human = String::from_utf8_lossy(&warm.stdout);
    assert!(
        human.contains("cached"),
        "the rebuilt image must be cached on the next boot: {human}"
    );
    assert!(
        !human.as_bytes().contains(&0x1b),
        "`NO_COLOR` must emit zero escape bytes: {human:?}"
    );

    // The literal owner check: a non-dev (`-F -dev` equivalent) boot keeps the image copy, so
    // `exec … ls -a /code` lists exactly the baked tree — no `.git`.
    let down = lab.run_in(&fork_project, &["down"]);
    assert!(
        down.status.success(),
        "{}",
        String::from_utf8_lossy(&down.stderr)
    );
    let image_copy = lab.run_in(&fork_project, &["up", "--no-default-features", "--json"]);
    let _ = lab.json(&image_copy, "image-copy fork up");
    let code = lab.exec(&fork_project, "web", &["ls", "-a", "/code"]);
    assert!(
        !code.split_whitespace().any(|name| name == ".git"),
        "the baked `/code` must never carry `.git`: {code}"
    );
    assert!(
        code.split_whitespace().any(|name| name == "app"),
        "the baked `/code` must carry the copied source: {code}"
    );

    let drop = lab.run(&["drop", "feat", "-f", "--json"]);
    let dropped = lab.json(&drop, "drop feat");
    assert_eq!(dropped["dropped"], "feat");
    let down = lab.run(&["down"]);
    assert!(
        down.status.success(),
        "{}",
        String::from_utf8_lossy(&down.stderr)
    );
    lab.daemons.0.assert_none_left();
}
