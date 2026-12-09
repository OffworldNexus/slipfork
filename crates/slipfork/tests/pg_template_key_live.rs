//! Live proof (real Btrfs, real `crun` pods, the registry's `postgres` images) that the golden
//! Postgres template follows the image each node runs. A default node builds `templates/postgres-18`
//! and a `version 17` node builds its own `templates/postgres-17`; each clone's `PG_VERSION` names
//! the major it was cloned from. A later default node adopts its sealed template without rebuilding
//! it, and a `postgres-17` template whose stamp went stale is rebuilt by the next boot that needs
//! it while the default template stays untouched.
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
use std::time::SystemTime;

use lab_daemons::{LabDaemons, StopOnDrop};
use live_lab::{
    assert_ready, expected_store_root, init_git, live_run_root, require_registry_egress,
    require_tmpfs_runtime_dir, require_tool, stderr, stdout,
};
use slipfork_world::{BtrfsEngine, PostgresLauncher, StoreLayout, WorldEngine, WorldName};

#[path = "support/lab_daemons.rs"]
#[allow(dead_code)]
mod lab_daemons;

#[path = "support/live_lab.rs"]
#[allow(dead_code)]
mod live_lab;

/// The default node: no declared `version`, so it runs `postgres:18`.
const DEFAULT_WORLD: &str = "pgkey-default";
/// A node declaring `version 17`: it must build and adopt its own `postgres-17` template.
const V17_WORLD: &str = "pgkey-v17";
/// The default node booted again: it must adopt the sealed `postgres-18` template.
const ADOPT_WORLD: &str = "pgkey-adopt";
/// A fresh `version 17` node booted after the `postgres-17` stamp was made stale.
const STALE_WORLD: &str = "pgkey-stale";
const WORLDS: [&str; 4] = [DEFAULT_WORLD, V17_WORLD, ADOPT_WORLD, STALE_WORLD];

const DEFAULT_PG: &str = "postgres pg {\n  database app_db\n}\n";
const V17_PG: &str = "postgres pg {\n  version 17\n  database app_db\n}\n";

const STAMP_FILE: &str = "SLIPFORK_TEMPLATE_VERSION";
const TEMPLATE_18: &str = "templates/postgres-18";
const TEMPLATE_17: &str = "templates/postgres-17";
const STAMP_18: &str = "postgres:18/initdb/v1";
const STAMP_17: &str = "postgres:17/initdb/v1";
/// A stamp from a superseded `initdb` contract: it must never be served.
const STALE_STAMP_17: &str = "postgres:17/initdb/v0";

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
            Some(format!("slipfork/pods/{STALE_WORLD}--pg/control.sock").as_str()),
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

    fn layout(&self) -> StoreLayout {
        StoreLayout::at(&self.store_root)
    }

    fn template(&self, relative: &str) -> PathBuf {
        self.store_root.join(relative)
    }

    /// The `PG_VERSION` of the world's own `PGDATA` clone: the major it was cloned from.
    fn clone_major(&self, world: &str) -> String {
        let world = WorldName::parse(world).expect("valid world name");
        let clone = PostgresLauncher::new(self.layout(), world).clone_path("pg");
        fs::read_to_string(clone.join("PG_VERSION"))
            .expect("the world's PGDATA clone holds PG_VERSION")
            .trim()
            .to_owned()
    }

    fn is_sealed(&self, template: &Path) -> bool {
        BtrfsEngine::new(self.layout())
            .is_sealed(template)
            .expect("read the template seal")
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
        self.daemons.0.stop();
    }
}

/// The Btrfs subvolume id of `template`, read with `btrfs inspect-internal rootid`, which runs as
/// the lab user (`subvolume show` needs CAP_SYS_ADMIN). A subvolume's top directory always reports
/// inode 256, so the id is what changes when a rebuild promotes a new subvolume onto the same path.
fn subvolume_id(template: &Path) -> u64 {
    let btrfs = require_tool("btrfs");
    let output = Command::new(btrfs)
        .args(["inspect-internal", "rootid"])
        .arg(template)
        .output()
        .expect("run `btrfs inspect-internal rootid`");
    assert!(
        output.status.success(),
        "fail closed: `btrfs inspect-internal rootid {}` failed:\n{}\nnext: run on a Btrfs mount the lab user owns",
        template.display(),
        stderr(&output)
    );
    stdout(&output)
        .trim()
        .parse()
        .expect("`btrfs inspect-internal rootid` prints the subvolume id")
}

fn stamp_mtime(template: &Path) -> SystemTime {
    fs::metadata(template.join(STAMP_FILE))
        .and_then(|meta| meta.modified())
        .expect("the template stamp must exist with a modification time")
}

fn assert_stamp(template: &Path, expected: &str) {
    let stamp = fs::read_to_string(template.join(STAMP_FILE))
        .unwrap_or_else(|error| panic!("read {}: {error}", template.display()));
    assert_eq!(
        stamp.trim(),
        expected,
        "`{}` must carry the stamp of the image it was built from",
        template.display()
    );
}

/// Sets or clears `BTRFS_SUBVOL_RDONLY` on a template in this run's own store.
fn set_read_only(template: &Path, read_only: bool) {
    let btrfs = require_tool("btrfs");
    let value = if read_only { "true" } else { "false" };
    let status = Command::new(btrfs)
        .args(["property", "set", "-ts"])
        .arg(template)
        .args(["ro", value])
        .status()
        .expect("run `btrfs property set`");
    assert!(
        status.success(),
        "fail closed: could not set ro={value} on `{}`.\nnext: run on a Btrfs mount the lab user owns",
        template.display()
    );
}

/// Each node builds and adopts its own major's template; a stale stamp triggers a rebuild.
#[test]
fn the_golden_postgres_template_follows_the_image_each_node_runs() {
    require_registry_egress();
    let run = Run::new();
    let t18 = run.template(TEMPLATE_18);
    let t17 = run.template(TEMPLATE_17);

    // The default node builds the default template and its clone is a postgres-18 cluster.
    let default = run.project(DEFAULT_WORLD, DEFAULT_PG);
    assert_ready(&run.slipfork(&default, &["up"]));
    assert_stamp(&t18, STAMP_18);
    assert!(run.is_sealed(&t18), "the default template must be sealed");
    assert_eq!(run.clone_major(DEFAULT_WORLD), "18");
    let t18_built = stamp_mtime(&t18);

    // A `version 17` node builds its own template. It never adopts the default template, and
    // booting it leaves the default template's stamp untouched.
    let v17 = run.project(V17_WORLD, V17_PG);
    assert_ready(&run.slipfork(&v17, &["up"]));
    assert_stamp(&t17, STAMP_17);
    assert!(
        run.is_sealed(&t17),
        "the postgres-17 template must be sealed"
    );
    assert_eq!(
        run.clone_major(V17_WORLD),
        "17",
        "a version 17 node must clone a postgres-17 cluster, never the default one"
    );
    assert_eq!(
        stamp_mtime(&t18),
        t18_built,
        "a version 17 node must not rebuild the default template"
    );
    let t17_built = stamp_mtime(&t17);

    // The default node booted again adopts the sealed postgres-18 template: no rebuild.
    let adopt = run.project(ADOPT_WORLD, DEFAULT_PG);
    assert_ready(&run.slipfork(&adopt, &["up"]));
    assert_eq!(run.clone_major(ADOPT_WORLD), "18");
    assert_eq!(
        stamp_mtime(&t18),
        t18_built,
        "the default node must adopt its sealed template, not re-initdb it"
    );
    assert_eq!(
        stamp_mtime(&t17),
        t17_built,
        "adopting the default template must leave the postgres-17 template alone"
    );

    // A stale stamp on the sealed postgres-17 template: unseal this run's own copy, record a
    // superseded contract, reseal, then boot a fresh version 17 node. The boot must rebuild the
    // template with the current stamp and keep the default template untouched.
    set_read_only(&t17, false);
    fs::write(t17.join(STAMP_FILE), format!("{STALE_STAMP_17}\n")).expect("plant a stale stamp");
    set_read_only(&t17, true);
    assert!(
        run.is_sealed(&t17),
        "the planted template must be sealed before the boot"
    );

    let t17_subvolume = subvolume_id(&t17);
    let stale = run.project(STALE_WORLD, V17_PG);
    assert_ready(&run.slipfork(&stale, &["up"]));
    assert_stamp(&t17, STAMP_17);
    assert_ne!(
        subvolume_id(&t17),
        t17_subvolume,
        "a stale stamp must rebuild the postgres-17 template onto a new subvolume, not serve it"
    );
    assert!(
        run.is_sealed(&t17),
        "the rebuilt postgres-17 template must be sealed"
    );
    assert_eq!(run.clone_major(STALE_WORLD), "17");
    assert_eq!(
        stamp_mtime(&t18),
        t18_built,
        "rebuilding postgres-17 must leave the default template untouched"
    );
    run.daemons.0.assert_none_left();
}
