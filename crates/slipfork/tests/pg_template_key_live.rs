//! Live proof (real Btrfs, real `crun` pods, the registry's `postgres` images) that the Postgres
//! `initdb` cluster is a sealed `seed` node of the snapshot store, leased by every world that uses
//! it. A default node and a `version 17` node each seal their own seed; a second default node
//! leases the same seed without a second `initdb`; zero-grace `gc` keeps the seeds of running worlds
//! and sweeps an unleased seed after `down`; and a world that already owns its `PGDATA` keeps its
//! data and runs no `initdb` on its next `up`.
//!
//! Feature `live` only (`make live-test`, which provisions `SLIPFORK_TEST_ROOT` on a Btrfs mount,
//! with registry egress for the `postgres` images). Every missing capability fails closed.

#![cfg(feature = "live")]

#[path = "support/spawn.rs"]
mod spawn;

use crate::spawn::{SLIPFORK_HINT, SpawnExplained};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use lab_daemons::{LabDaemons, StopOnDrop};
use live_lab::{
    assert_ready, create_fork_branch, expected_store_root, init_git, live_run_root,
    require_registry_egress, require_tmpfs_runtime_dir, require_tool, stderr, stdout,
};
use slipfork_world::{
    BtrfsEngine, Dirtiness, LEASE_FILE, Lease, NodeKey, PostgresLauncher, StoreLayout, WorldEngine,
    WorldName,
};

#[path = "support/lab_daemons.rs"]
#[allow(dead_code)]
mod lab_daemons;

#[path = "support/live_lab.rs"]
#[allow(dead_code)]
mod live_lab;

/// The default node: no declared `version`, so it runs `postgres:18`.
const DEFAULT_WORLD: &str = "pgkey-default";
/// A node declaring `version 17`: it seals its own seed beside the default one.
const V17_WORLD: &str = "pgkey-v17";
/// A second default node: it must lease the sealed default seed without a second `initdb`.
const ADOPT_WORLD: &str = "pgkey-adopt";
const WORLDS: [&str; 3] = [DEFAULT_WORLD, V17_WORLD, ADOPT_WORLD];
/// A fork of the default world: it leases the parent's seed without rebuilding it.
const FORK: &str = "feat-pg";

const DEFAULT_PG: &str = "postgres pg {\n  database app_db\n}\n";
const V17_PG: &str = "postgres pg {\n  version 17\n  database app_db\n}\n";

/// A file the default world writes into its own `PGDATA` clone; it must survive every step below.
const MARKER: &str = "slipfork-live-marker";

/// The scratch root plus its store: `Drop` always tears the worlds down and removes the run.
///
/// Drop order: the `RunRoot` is the last field, so the guards above stop before its directory is reaped.
struct Run {
    runtime: PathBuf,
    data_home: PathBuf,
    store_root: PathBuf,
    daemons: StopOnDrop,
    root: live_lab::RunRoot,
}

impl Run {
    fn new() -> Self {
        let mut root = live_run_root("pgkey");
        let data_home = root.join("data");
        let store_root = expected_store_root(&root, &data_home);
        let runtime = require_tmpfs_runtime_dir(
            &format!("pgkey-{}", std::process::id()),
            Some(format!("slipfork/pods/{DEFAULT_WORLD}--pg/control.sock").as_str()),
        );
        root.adopt(runtime.clone());
        let daemons = StopOnDrop(LabDaemons::new(&runtime, &root.join("state")));
        Self {
            runtime,
            data_home,
            store_root,
            daemons,
            root,
        }
    }

    /// A project named after its world, holding one Forkfile and a git seed.
    fn project(&self, world: &str, resource: &str) -> PathBuf {
        let project = self.root.join(world);
        fs::create_dir_all(&project).expect("create the project directory");
        fs::write(
            project.join("Forkfile"),
            format!("# forkfile: 0.1\n\n{resource}"),
        )
        .expect("write Forkfile");
        init_git(&project);
        project
    }

    fn command(&self, project: &Path, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_slipfork"));
        command
            .args(args)
            .current_dir(project)
            .env("NO_COLOR", "1")
            .env("XDG_RUNTIME_DIR", &self.runtime)
            .env("XDG_STATE_HOME", self.root.join("state"))
            .env("XDG_DATA_HOME", &self.data_home);
        command
    }

    fn slipfork(&self, project: &Path, args: &[&str]) -> Output {
        self.command(project, args).output_explained(SLIPFORK_HINT)
    }

    /// Runs one verb that must succeed, naming the verb in the failure.
    fn must(&self, project: &Path, args: &[&str]) {
        let output = self.slipfork(project, args);
        assert!(
            output.status.success(),
            "`slipfork {}` failed:\n{}",
            args.join(" "),
            stderr(&output)
        );
    }

    fn layout(&self) -> StoreLayout {
        StoreLayout::at(&self.store_root)
    }

    /// `<store>/snapshots/<key>`: the sealed seed node a key names.
    fn seed_dir(&self, key: &NodeKey) -> PathBuf {
        self.layout().snapshots_root().join(key.as_hex())
    }

    /// The lease a world wrote at `ready`, which names its seed keys.
    fn lease(&self, world: &str) -> Lease {
        let world = WorldName::parse(world).expect("valid world name");
        let path = self.layout().world(&world).join(LEASE_FILE);
        Lease::read(&path).unwrap_or_else(|error| {
            panic!("the world lease `{}` must parse: {error}", path.display())
        })
    }

    /// The one seed a world leases: the `postgres` resource's key.
    fn single_seed(&self, world: &str) -> NodeKey {
        let seeds = self.lease(world).seeds;
        assert_eq!(
            seeds.len(),
            1,
            "one postgres resource leases one seed: {seeds:?}"
        );
        seeds[0]
    }

    /// The world's own `PGDATA` clone: `<store>/worlds/<world>.pg.pg`.
    fn pgdata(&self, world: &str) -> PathBuf {
        let world = WorldName::parse(world).expect("valid world name");
        PostgresLauncher::new(self.layout(), world).clone_path("pg")
    }

    /// The `PG_VERSION` of the world's own `PGDATA` clone: the major it was cloned from.
    fn clone_major(&self, world: &str) -> String {
        fs::read_to_string(self.pgdata(world).join("PG_VERSION"))
            .expect("the world's PGDATA clone holds PG_VERSION")
            .trim()
            .to_owned()
    }

    fn is_sealed(&self, path: &Path) -> bool {
        BtrfsEngine::new(self.layout())
            .is_sealed(path)
            .expect("read the seed seal")
    }
}

impl Drop for Run {
    fn drop(&mut self) {
        for world in WORLDS {
            // A world the run never reached has no project directory, so there is nothing to stop.
            let project = self.root.join(world);
            if project.is_dir() {
                let _ = self.command(&project, &["down"]).output();
            }
            if let Ok(name) = WorldName::parse(world) {
                let _ = BtrfsEngine::new(self.layout()).drop_world(&name);
            }
        }
        let fork_project = self.root.join(DEFAULT_WORLD).join(".forks").join(FORK);
        if fork_project.is_dir() {
            let _ = self.command(&fork_project, &["down"]).output();
        }
        if let Ok(name) = WorldName::parse(&format!("{FORK}--{DEFAULT_WORLD}")) {
            let _ = BtrfsEngine::new(self.layout()).drop_world(&name);
        }
        self.daemons.0.stop();
    }
}

/// The Btrfs subvolume id of `path`, read with `btrfs inspect-internal rootid`, which runs as the
/// lab user (`subvolume show` needs CAP_SYS_ADMIN). A reused seed keeps its id; a rebuilt one never
/// does, so the id proves whether `initdb` ran again.
fn subvolume_id(path: &Path) -> u64 {
    let btrfs = require_tool("btrfs");
    let output = Command::new(btrfs)
        .args(["inspect-internal", "rootid"])
        .arg(path)
        .output()
        .expect("run `btrfs inspect-internal rootid`");
    assert!(
        output.status.success(),
        "fail closed: `btrfs inspect-internal rootid {}` failed:\n{}\nnext: run on a Btrfs mount the lab user owns",
        path.display(),
        stderr(&output)
    );
    stdout(&output)
        .trim()
        .parse()
        .expect("`btrfs inspect-internal rootid` prints the subvolume id")
}

/// A line `initdb` prints on every run, fresh or over an existing directory: the seed's output.
const INITDB_LINE: &str = "running bootstrap script";

/// The settled `pg` verdict rows of one `up` (`✓`/`✗` lines naming the `resource` `pg`), with their
/// line numbers.
fn settled_pg_rows(stdout: &str) -> Vec<(usize, String)> {
    stdout
        .lines()
        .enumerate()
        .filter(|(_, line)| {
            let line = line.trim_start();
            (line.starts_with('✓') || line.starts_with('✗'))
                && line.contains("resource")
                && line.split_whitespace().any(|word| word == "pg")
        })
        .map(|(index, line)| (index, line.to_owned()))
        .collect()
}

/// A reused or owned `PGDATA` runs no `initdb`, so its `up` streams no initdb output.
fn assert_no_initdb(output: &Output, label: &str) {
    let text = stdout(output);
    assert!(
        !text.lines().any(|line| line.contains(INITDB_LINE)),
        "{label} must run no initdb:\n{text}"
    );
}

/// Removes every `seed` node from the store's `snapshots/`: each record's `kind` names it, and its
/// subvolume and record go together. CI runs every live suite against one Btrfs mount, so a suite
/// that ran earlier can leave a seed behind.
fn remove_seed_nodes(layout: &StoreLayout, engine: &BtrfsEngine) {
    let snapshots = layout.snapshots_root();
    let Ok(entries) = fs::read_dir(&snapshots) else {
        return;
    };
    for entry in entries {
        let record_path = entry.expect("read a snapshot entry").path();
        let Some(stem) = record_path
            .file_name()
            .and_then(|name| name.to_str())
            .and_then(|name| name.strip_suffix(".json"))
            .map(str::to_owned)
        else {
            continue;
        };
        let bytes = fs::read(&record_path).expect("read a snapshot record");
        let record: serde_json::Value =
            serde_json::from_slice(&bytes).expect("parse a snapshot record");
        if record["kind"] != "seed" {
            continue;
        }
        let node = snapshots.join(&stem);
        if node.exists() {
            engine
                .destroy(&node, Dirtiness::Clean, true)
                .expect("remove a stale seed subvolume");
        }
        fs::remove_file(&record_path).expect("remove a stale seed record");
    }
}

/// Each node seals its own seed, a second node reuses it, gc follows the leases, and an owned
/// `PGDATA` survives a gc that sweeps its unleased seed.
#[test]
fn the_postgres_seed_is_a_sealed_node_every_world_leases() {
    require_registry_egress();
    let run = Run::new();

    // The default node runs `initdb` once, seals its seed, and its lease names that seed.
    let default = run.project(DEFAULT_WORLD, DEFAULT_PG);
    // Start from a store with no seed node, so this first `up` builds its seed.
    remove_seed_nodes(&run.layout(), &BtrfsEngine::new(run.layout()));
    let first_up = run.slipfork(&default, &["up"]);
    assert_ready(&first_up);
    let first = stdout(&first_up);
    // The renderer's view of the boot, kept in the log for the evidence trail.
    println!("first up stdout:\n{first}");
    println!("first up stderr:\n{}", stderr(&first_up));
    let pg_rows = settled_pg_rows(&first);
    assert_eq!(
        pg_rows.len(),
        1,
        "the first up settles exactly one `pg` row:\n{first}"
    );
    let initdb = first
        .lines()
        .position(|line| line.contains(INITDB_LINE))
        .unwrap_or_else(|| {
            panic!("the first up streams real initdb output under the `pg` row:\n{first}")
        });
    assert!(
        initdb < pg_rows[0].0,
        "initdb output streams before the `pg` row settles:\n{first}"
    );
    let seed18 = run.single_seed(DEFAULT_WORLD);
    let seed18_dir = run.seed_dir(&seed18);
    assert!(
        run.is_sealed(&seed18_dir),
        "the default seed must be a sealed snapshot node"
    );
    assert_eq!(run.clone_major(DEFAULT_WORLD), "18");
    let seed18_id = subvolume_id(&seed18_dir);
    let marker = run.pgdata(DEFAULT_WORLD).join(MARKER);
    fs::write(&marker, "kept\n").expect("plant the PGDATA marker");

    // A `version 17` node seals its own seed; the 18 seed is untouched.
    let v17 = run.project(V17_WORLD, V17_PG);
    assert_ready(&run.slipfork(&v17, &["up"]));
    let seed17 = run.single_seed(V17_WORLD);
    assert_ne!(seed17, seed18, "a version 17 node keys its own seed");
    let seed17_dir = run.seed_dir(&seed17);
    assert!(
        run.is_sealed(&seed17_dir),
        "the postgres-17 seed must be a sealed snapshot node"
    );
    assert_eq!(run.clone_major(V17_WORLD), "17");
    assert_eq!(
        subvolume_id(&seed18_dir),
        seed18_id,
        "booting version 17 must not rebuild the default seed"
    );

    // A second default node leases the same seed: same subvolume, no second `initdb`.
    let adopt = run.project(ADOPT_WORLD, DEFAULT_PG);
    let adopt_up = run.slipfork(&adopt, &["up"]);
    assert_ready(&adopt_up);
    assert_no_initdb(&adopt_up, "the reused seed's up");
    assert_eq!(
        run.single_seed(ADOPT_WORLD),
        seed18,
        "a second default world leases the same seed"
    );
    assert_eq!(run.clone_major(ADOPT_WORLD), "18");
    assert_eq!(
        subvolume_id(&seed18_dir),
        seed18_id,
        "the reused seed must be the same subvolume: initdb must not run again"
    );

    // Zero-grace gc keeps the seeds of running worlds.
    run.must(&default, &["gc"]);
    assert!(
        seed18_dir.is_dir() && seed17_dir.is_dir(),
        "gc must keep the seed of every running world"
    );

    // A fork leases its parent's seed without rebuilding it, and its next `up` is Idle.
    create_fork_branch(&default, FORK);
    run.must(&default, &["fork", FORK]);
    let fork_project = default.join(".forks").join(FORK);
    let fork_world = format!("{FORK}--{DEFAULT_WORLD}");
    assert_eq!(
        run.single_seed(&fork_world),
        seed18,
        "a fork must lease its parent's seed"
    );
    assert_eq!(
        subvolume_id(&seed18_dir),
        seed18_id,
        "forking must not rebuild the seed"
    );
    let fork_up = run.slipfork(&fork_project, &["up"]);
    assert_ready(&fork_up);
    assert!(
        stdout(&fork_up).contains("up to date"),
        "a fork's next `up` must be Idle (`up to date`): {}",
        stdout(&fork_up)
    );

    // Stop every world on the seed: nothing leases the 18 seed, so zero-grace gc sweeps it, while
    // the running version 17 world keeps its seed.
    run.must(&fork_project, &["down"]);
    run.must(&adopt, &["down"]);
    run.must(&default, &["down"]);
    run.must(&default, &["gc"]);
    assert!(
        !seed18_dir.exists(),
        "gc must sweep an unleased seed at zero grace"
    );
    assert!(
        seed17_dir.is_dir(),
        "the running version 17 world must keep its seed"
    );

    // The default world owns its `PGDATA` clone: its next `up` keeps the data and runs no `initdb`,
    // so the swept seed is never rebuilt for it.
    let owned_up = run.slipfork(&default, &["up"]);
    assert_ready(&owned_up);
    assert_no_initdb(&owned_up, "the owned PGDATA's up");
    assert_eq!(
        fs::read_to_string(&marker).expect("the owned PGDATA keeps its marker"),
        "kept\n",
        "an owned PGDATA must keep its data"
    );
    assert_eq!(run.clone_major(DEFAULT_WORLD), "18");
    assert!(
        !seed18_dir.exists(),
        "an owned PGDATA must not rebuild its seed"
    );
    assert_eq!(
        run.single_seed(DEFAULT_WORLD),
        seed18,
        "the lease keeps naming the seed key after the sweep"
    );
    run.daemons.0.assert_none_left();
}
