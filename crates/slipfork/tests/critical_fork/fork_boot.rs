//! Fork journey 1: cold and warm boot, the live seed, the pre-fork CHECKPOINT, and the fork itself.

use super::live_lab::create_fork_branch;
use super::*;

pub(super) fn phase(lab: &Lab) -> (PathBuf, PathBuf) {
    // `up` must never convert or replace the checkout it boots.
    let project_before = fs::metadata(&lab.project).expect("stat the project before `up`");

    // Cold boot: the eight shipped components (S3 buckets coalesce into one native server node).
    let up = lab.run(&["up", "--json"]);
    let reply = lab.json(&up, "up");
    let project_after = fs::metadata(&lab.project).expect("restat the project after `up`");
    assert_eq!(
        (project_after.ino(), project_after.dev()),
        (project_before.ino(), project_before.dev()),
        "`up` must never replace the checkout directory it boots"
    );
    let siblings: Vec<String> = fs::read_dir(lab.project.parent().expect("scratch root"))
        .expect("read the scratch root")
        .map(|entry| {
            entry
                .expect("read a scratch entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    assert!(
        !siblings.iter().any(|name| name.contains(".slipfork-adopt")),
        "`up` must never adopt a sibling: {siblings:?}"
    );
    let rows = reply["nodes"].as_array().expect("up --json nodes");
    let shipped = [
        "pg", "cache", "uploads", "assets", "api", "worker", "front", "mailpit",
    ];
    for row in shipped {
        assert!(
            rows.iter().any(|node| {
                node["name"] == row
                    && matches!(node["kind"].as_str(), Some("resource") | Some("service"))
                    && node["state"] == "ready"
            }),
            "`{row}` must be ready before `up` returns: {reply}"
        );
    }
    assert_eq!(
        rows.iter()
            .filter(|node| matches!(node["kind"].as_str(), Some("resource") | Some("service")))
            .count(),
        8,
        "exactly the eight shipped rows must finish once: {reply}"
    );
    assert!(
        rows.iter()
            .any(|node| node["kind"] == "hook" && node["name"] == "api:pre-deploy"),
        "the cold `up` must run the `pre-deploy` seed: {reply}"
    );
    // `cdn <id>` is cloud-only (`specs/01` §4): locally the public bucket keeps its own
    // `<bucket>.<world>.localhost` authority, and the retired `static-cdn` host must not route.
    assert_object(
        &lab.get("assets.demo.localhost", "/badge.svg"),
        "public-read 200",
    );
    assert!(
        lab.get("static-cdn.demo.localhost", "/badge.svg")
            .starts_with("HTTP/1.1 404"),
        "`cdn` is cloud-only; no `static-cdn` authority may exist locally"
    );
    assert!(
        lab.get("uploads.demo.localhost", "/audit.json")
            .starts_with("HTTP/1.1 403"),
        "the private `uploads` bucket must deny anonymous GET"
    );
    assert_object(&lab.get("demo.localhost", "/"), "Slipfork demo");
    let status = lab.get("demo.localhost", "/api/status");
    assert!(
        status.contains("\"health\":{\"postgres\":true,\"valkey\":true,\"s3\":true}"),
        "the status endpoint must report every backing service healthy: {status}"
    );
    assert!(
        status.contains("\"counts\":{\"items\":2,\"events\":1}"),
        "the seeded demo rows must be visible on the status endpoint: {status}"
    );

    // Warm boot with the paired stamps current: services spawn in parallel with `pg`.
    let down = lab.run(&["down"]);
    assert!(
        down.status.success(),
        "{}",
        String::from_utf8_lossy(&down.stderr)
    );
    let warm = lab.run(&["up", "--json"]);
    let warm_reply = lab.json(&warm, "warm up");
    // A warm reboot still reports exactly one completed row per shipped component.
    assert_eq!(
        warm_reply["nodes"]
            .as_array()
            .expect("warm up nodes")
            .iter()
            .filter(|node| matches!(node["kind"].as_str(), Some("resource") | Some("service")))
            .count(),
        8,
        "the warm summary must carry the eight shipped rows: {warm_reply}"
    );

    // Seed live state, then fork it.
    assert_eq!(
        lab.exec(
            &lab.project,
            "pg",
            &[
                "psql",
                "-U",
                "postgres",
                "-d",
                "app_db",
                "-tAc",
                "INSERT INTO items (title, done) VALUES ('parent-only', false)",
            ],
        ),
        "INSERT 0 1"
    );
    assert_eq!(
        lab.exec(&lab.project, "cache", &["valkey-cli", "ping"]),
        "PONG",
        "the booted valkey cache must answer a live ping"
    );
    assert_eq!(
        lab.exec(
            &lab.project,
            "cache",
            &["valkey-cli", "SET", "cache:key", "parent-value"]
        ),
        "OK"
    );

    // The shipped pre-fork wire CHECKPOINT must visibly advance the parent's checkpointer stats.
    let checkpoints_before: u64 = lab
        .exec(
            &lab.project,
            "pg",
            &[
                "psql",
                "-U",
                "postgres",
                "-d",
                "postgres",
                "-tAc",
                "SELECT num_timed + num_requested FROM pg_stat_checkpointer",
            ],
        )
        .parse()
        .expect("pg_stat_checkpointer before the fork");
    let pg_clone = lab.store_root.join("worlds/demo.pg.pg");
    let version = pg_clone.join("PG_VERSION");
    let version_mtime = fs::metadata(&version)
        .expect("PG_VERSION")
        .modified()
        .expect("mtime");

    create_fork_branch(&lab.project, "feat-auth");
    let fork_started = Instant::now();
    let fork = lab.run(&["fork", "feat-auth", "--json"]);
    let fork_reply = lab.json(&fork, "fork feat-auth");
    let fork_frames = lab.frames(&fork, "fork feat-auth");
    assert_one_fork_denominator(&fork_frames, "fork feat-auth");
    let checkpoints_after: u64 = lab
        .exec(
            &lab.project,
            "pg",
            &[
                "psql",
                "-U",
                "postgres",
                "-d",
                "postgres",
                "-tAc",
                "SELECT num_timed + num_requested FROM pg_stat_checkpointer",
            ],
        )
        .parse()
        .expect("pg_stat_checkpointer after the fork");
    assert!(
        checkpoints_after > checkpoints_before,
        "the pre-fork wire CHECKPOINT must run in the parent world ({checkpoints_before} -> {checkpoints_after})"
    );
    assert_eq!(
        fork_reply["url"], "http://feat-auth--demo.localhost",
        "{fork_reply}"
    );
    assert_object(
        &lab.get("feat-auth--demo.localhost", "/"),
        "feat-auth--demo",
    );
    println!(
        "measured spawn -> fork first 200: {:?} (snapshot_ms={})",
        fork_started.elapsed(),
        fork_reply["snapshot_ms"]
    );

    // Warm-up + three samples. Each sample reports `snapshot_ms` and asserts the fork is a CoW subvolume; the honest
    // end-to-end gate for the 8-pod spawn-to-first-200 is `< 8.0s` (measured `~5.5s` median on the
    // 4-vCPU droplet) giving 2-vCPU GitHub Actions loop-Btrfs headroom now that the
    // `@uv run`/`@pnpm exec` wrappers are gone. Every sample waits for its 200.
    let warmup = lab.sample("warmup");
    println!("discarded warm-up: {warmup:?}");
    let mut samples = vec![
        lab.sample("sample-1"),
        lab.sample("sample-2"),
        lab.sample("sample-3"),
    ];
    samples.sort_unstable();
    let median = samples[1];
    println!("fork samples: {samples:?} (median {median:?})");
    assert!(
        median < Duration::from_secs_f64(8.0),
        "the 8-component fork median must stay < 8.0s (measured ~5.5s on the 4-vCPU droplet; \
         2-vCPU GitHub Actions loop-Btrfs headroom) (samples {samples:?})"
    );

    let fork_project = lab.fork_project();
    let fork_world = lab.fork_world();
    assert!(
        is_subvolume_path(&fork_project).unwrap_or(false),
        "fork checkout"
    );
    assert!(
        is_subvolume_path(&fork_world).unwrap_or(false),
        "fork world"
    );
    let parent_stamp: serde_json::Value = serde_json::from_slice(
        &fs::read(
            lab.store_root
                .join("worlds/demo/.slipfork-world-stamp.json"),
        )
        .expect("parent stamp"),
    )
    .expect("parent stamp JSON");
    let fork_stamp: serde_json::Value = serde_json::from_slice(
        &fs::read(fork_world.join(".slipfork-world-stamp.json")).expect("fork stamp"),
    )
    .expect("fork stamp JSON");
    assert_eq!(
        parent_stamp["world_epoch"], fork_stamp["world_epoch"],
        "a fork must reuse the parent's `world_epoch`"
    );
    assert!(
        parent_stamp["pre_deploy"]
            .as_object()
            .is_some_and(|map| !map.is_empty()),
        "the world stamp must persist the `pre-deploy` digest"
    );
    assert!(
        !fork_frames
            .iter()
            .any(|frame| { frame["event"] == "finished" && frame["name"] == "api:pre-deploy" }),
        "a matching epoch must not re-run `pre-deploy`: {fork_frames:?}"
    );
    // Parent image subvolumes are adopted: neither Dockerfile is re-evaluated or re-sealed, and
    // `arg VITE_CDN_URL = static-cdn.url` keeps the parent digest.
    assert!(
        !fork_frames.iter().any(|frame| {
            let text = frame["line"].as_str().unwrap_or_default();
            text.contains("dockerfile backend")
                || text.contains("dockerfile frontend")
                || text.contains("streaming")
                || text.contains("manifest ")
        }),
        "a fork must not rebuild or re-download image layers: {fork_frames:?}"
    );
    // Spawn overlap on a stamps-current boot is proven from the live frame stream: a service's
    // `started` frame arrives before `pg` finishes. `nodes` keeps only completed rows.
    let api_spawn = fork_frames
        .iter()
        .position(|frame| {
            frame["event"] == "started" && frame["kind"] == "service" && frame["name"] == "api"
        })
        .expect("a service `started` frame");
    let pg_ready = fork_frames
        .iter()
        .position(|frame| {
            frame["event"] == "finished" && frame["kind"] == "resource" && frame["name"] == "pg"
        })
        .expect("a `pg` ready frame");
    assert!(
        api_spawn < pg_ready,
        "a service must start before `pg` is ready on a current epoch: {fork_frames:?}"
    );

    // Positive adoption evidence, not merely the absence of rebuild lines.
    for image in ["backend", "frontend"] {
        assert!(
            fork_frames.iter().any(|frame| {
                frame["kind"] == "image" && frame["name"] == image && frame["state"] == "cached"
            }),
            "a fork with a current epoch must report `{image}` as `cached`: {fork_frames:?}"
        );
    }
    let branch = Command::new(require_tool("git"))
        .arg("-C")
        .arg(&fork_project)
        .args(["rev-parse", "--abbrev-ref", "HEAD"])
        .output()
        .expect("read the fork branch");
    assert_eq!(String::from_utf8_lossy(&branch.stdout).trim(), "feat-auth");

    // Live PG rows, Valkey keys, and S3 objects survive the CoW snapshot.
    assert_eq!(
        lab.exec(
            &fork_project,
            "pg",
            &[
                "psql",
                "-U",
                "postgres",
                "-d",
                "app_db",
                "-tAc",
                "SELECT count(*) FROM items",
            ],
        ),
        "3",
        "the seeded PG rows must exist inside the fork"
    );
    assert_eq!(
        lab.exec(&fork_project, "cache", &["valkey-cli", "GET", "cache:key"]),
        "parent-value"
    );
    assert_object(
        &lab.get("assets.feat-auth--demo.localhost", "/badge.svg"),
        "public-read 200",
    );

    // Post-fork parent writes stay on the parent's side of the CoW boundary.
    assert_eq!(
        lab.exec(
            &lab.project,
            "pg",
            &[
                "psql",
                "-U",
                "postgres",
                "-d",
                "app_db",
                "-tAc",
                "INSERT INTO items (title, done) VALUES ('late', false)",
            ],
        ),
        "INSERT 0 1"
    );
    assert_eq!(
        lab.exec(
            &fork_project,
            "pg",
            &[
                "psql",
                "-U",
                "postgres",
                "-d",
                "app_db",
                "-tAc",
                "SELECT count(*) FROM items",
            ],
        ),
        "3",
        "a parent INSERT after `fork` must not appear inside the fork"
    );
    let late = lab.signed_put(
        "assets.demo.localhost",
        "/assets/parent-only.txt",
        "/parent-only.txt",
        "late object",
    );
    assert!(late.starts_with("HTTP/1.1 200"), "{late}");
    assert!(
        lab.get("assets.feat-auth--demo.localhost", "/parent-only.txt")
            .starts_with("HTTP/1.1 404"),
        "a parent S3 PUT after `fork` must not appear inside the fork"
    );

    assert_eq!(
        fs::metadata(&version)
            .expect("PG_VERSION")
            .modified()
            .expect("mtime"),
        version_mtime,
        "fork must never rewrite `PG_VERSION`"
    );

    (fork_project, fork_world)
}
