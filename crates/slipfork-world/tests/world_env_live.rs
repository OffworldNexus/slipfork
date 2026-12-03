//! Live (real Btrfs) lifecycle of the world-owned `uv` venv subvolume `envs/<world>/<image>`.
//!
//! Nothing here is mocked: every assertion runs against real subvolumes. The suite fails closed on
//! a non-Btrfs scratch root instead of skipping, because a skipped CoW suite hides broken snapshots.

#![cfg(feature = "live")]

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Barrier;
use std::thread;
use std::time::{SystemTime, UNIX_EPOCH};

use slipfork_world::{
    BtrfsEngine, Dirtiness, ForkName, StoreLayout, WorldEngine, WorldName, is_btrfs_path,
    is_subvolume_path,
};

const MOUNT_REMEDY: &str = "mount -o user_subvol_rm_allowed,noatime <device> <mount>";

fn scratch_root() -> PathBuf {
    if let Some(root) = std::env::var_os("SLIPFORK_TEST_ROOT") {
        return PathBuf::from(root);
    }
    let home = std::env::var_os("HOME")
        .expect("fail closed: HOME is unset; export SLIPFORK_TEST_ROOT=<btrfs dir>");
    PathBuf::from(home).join(".cache/slipfork/tests")
}

/// A fresh run directory on Btrfs, failing closed on tmpfs or a non-Btrfs mount.
fn live_run_root() -> PathBuf {
    let scratch = scratch_root();
    assert!(
        !scratch.starts_with("/tmp"),
        "fail closed: `{}` is RAM-backed tmpfs and has no Btrfs ioctls.\nnext: set SLIPFORK_TEST_ROOT to a Btrfs directory",
        scratch.display()
    );
    fs::create_dir_all(&scratch).expect("create Btrfs scratch root");
    match is_btrfs_path(&scratch) {
        Ok(true) => {}
        Ok(false) => panic!(
            "fail closed: `{}` is not on Btrfs.\nnext: run on a Btrfs host or export SLIPFORK_TEST_ROOT=<btrfs dir>; {MOUNT_REMEDY}",
            scratch.display()
        ),
        Err(err) => panic!(
            "fail closed: probing `{}` failed: {err}\nnext: {MOUNT_REMEDY}",
            scratch.display()
        ),
    }
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system clock reads before the epoch")
        .as_nanos();
    let run = scratch.join(format!("env-{}-{nanos}", std::process::id()));
    fs::create_dir_all(&run).expect("create run root");
    run
}

/// Tears one run down even when an assertion panics first.
///
/// Subvolumes under the store cannot be removed by `remove_dir_all`, so the world is dropped
/// through the engine (which sweeps its venvs, clones, and forks) before the directory goes.
struct RunGuard {
    engine: BtrfsEngine,
    world: WorldName,
    run: PathBuf,
    /// Entries the test planted on disk that the engine's own sweep cannot classify (a
    /// self-referential symlink fails every probe), unlinked before the world is dropped.
    unlink: Vec<PathBuf>,
}

impl Drop for RunGuard {
    fn drop(&mut self) {
        for path in &self.unlink {
            if let Err(err) = fs::remove_file(path)
                && err.kind() != io::ErrorKind::NotFound
            {
                eprintln!("leak: cannot unlink `{}`: {err}", path.display());
            }
        }
        let dropped = self.engine.drop_world(&self.world);
        if let Err(err) = &dropped {
            eprintln!(
                "leak: drop_world({}) failed; subvolumes under `{}` may remain: {err}",
                self.world.as_str(),
                self.run.display()
            );
        }
        if let Err(err) = fs::remove_dir_all(&self.run) {
            eprintln!("leak: cannot remove `{}`: {err}", self.run.display());
        }
        // A failing assertion already unwinds; only a clean run must prove it leaked nothing.
        if !thread::panicking() {
            dropped.expect("the success path must not leak Btrfs subvolumes");
        }
    }
}

fn marker(env: &Path, name: &str) -> PathBuf {
    env.join("bin").join(name)
}

/// One venv is created once, kept across repeated `up`s, forks as an independent CoW subvolume,
/// and is removed with its fork or its world. The checkout is never written.
#[test]
fn a_world_venv_is_kept_forks_independently_and_drops_with_its_owner() {
    let run = live_run_root();
    let store = run.join("mount");
    fs::create_dir_all(&store).expect("create mount");
    let engine = BtrfsEngine::new(StoreLayout::new(&store));
    let layout = engine.layout().clone();
    let project = run.join("checkout");
    fs::create_dir_all(&project).expect("create checkout");
    fs::write(project.join("uv.lock"), "version = 1\n").expect("write lock");
    let host_venv = project.join(".venv/bin");
    fs::create_dir_all(&host_venv).expect("host venv");
    fs::write(host_venv.join("python"), "host interpreter\n").expect("host python");

    let world = WorldName::parse("w").expect("world name");
    let _guard = RunGuard {
        engine: engine.clone(),
        world: world.clone(),
        run: run.clone(),
        unlink: Vec::new(),
    };
    engine.create_world(&world).expect("create world");

    // Created once as a writable subvolume, and the same path on every later `up`.
    let env = engine.ensure_env(&world, "dev").expect("create venv");
    assert!(
        is_subvolume_path(&env).expect("probe venv"),
        "venv is a subvolume"
    );
    assert_eq!(env, layout.world_env(&world, "dev"));
    fs::create_dir_all(env.join("bin")).expect("venv bin");
    fs::write(marker(&env, "granian"), "parent\n").expect("parent marker");
    let again = engine.ensure_env(&world, "dev").expect("keep venv");
    assert_eq!(again, env);
    assert!(marker(&env, "granian").is_file(), "an `up` keeps the venv");

    // An image name is one path component; anything else never escapes `envs/<world>`.
    assert!(engine.ensure_env(&world, "../escape").is_err());
    assert!(engine.ensure_env(&world, "a/b").is_err());

    // A fork snapshots the venv with the world: the fork's venv carries the parent's files.
    let fork = ForkName::parse("f1").expect("fork name");
    let paths = engine.fork(&project, &world, &fork).expect("fork");
    let forked = StoreLayout::fork_world_name(&paths.root, &fork);
    let fork_env = layout.world_env(&forked, "dev");
    assert!(is_subvolume_path(&fork_env).expect("probe fork venv"));
    assert_eq!(
        fs::read_to_string(marker(&fork_env, "granian")).expect("fork marker"),
        "parent\n"
    );

    // Independent after publication: a fork's write never reaches the parent, and back.
    fs::write(marker(&fork_env, "child"), "fork\n").expect("fork write");
    assert!(!marker(&env, "child").exists(), "a fork's venv is its own");
    fs::write(marker(&env, "parent-only"), "parent\n").expect("parent write");
    assert!(!marker(&fork_env, "parent-only").exists());

    // The checkout's `.venv` is neither read nor written by the engine.
    assert_eq!(
        fs::read_to_string(host_venv.join("python")).expect("host python"),
        "host interpreter\n"
    );

    // Dropping the fork removes its venv; dropping the world removes the parent's.
    engine
        .drop_fork(&project, &world, &fork, Dirtiness::Clean, false)
        .expect("drop fork");
    assert!(!layout.world_envs(&forked).exists(), "fork venv is gone");
    assert!(env.exists(), "parent venv survives a fork drop");

    engine.drop_world(&world).expect("drop world");
    assert!(!layout.world_envs(&world).exists(), "world venv is gone");
    assert!(!layout.world(&world).exists());
}

/// A venv whose probe errors fails the fork closed: the fork is never reported as created, and
/// nothing of it survives. The probe error here is a self-referential symlink (`ELOOP`), which the
/// old `unwrap_or(false)` probe treated as "not a venv" and forked without it.
#[test]
fn a_fork_fails_closed_when_an_env_probe_errors() {
    let run = live_run_root();
    let store = run.join("mount");
    fs::create_dir_all(&store).expect("create mount");
    let engine = BtrfsEngine::new(StoreLayout::new(&store));
    let layout = engine.layout().clone();
    let project = run.join("checkout");
    fs::create_dir_all(&project).expect("create checkout");
    let world = WorldName::parse("probe").expect("world name");
    let mut guard = RunGuard {
        engine: engine.clone(),
        world: world.clone(),
        run: run.clone(),
        unlink: Vec::new(),
    };
    engine.create_world(&world).expect("create world");
    let env = engine.ensure_env(&world, "dev").expect("create venv");

    let broken = layout.world_envs(&world).join("broken");
    std::os::unix::fs::symlink(&broken, &broken).expect("self-referential symlink");
    guard.unlink.push(broken.clone());

    let fork = ForkName::parse("f1").expect("fork name");
    let forked = StoreLayout::fork_world_name(&world, &fork);
    let outcome = engine.fork(&project, &world, &fork);
    assert!(
        outcome.is_err(),
        "a venv the engine cannot classify must fail the fork"
    );
    assert!(!layout.world(&forked).exists(), "no fork world survives");
    assert!(
        !layout.world_envs(&forked).exists(),
        "no fork venv dir survives"
    );
    assert!(
        !project.join(".forks/f1").exists(),
        "no fork checkout survives"
    );
    assert!(is_subvolume_path(&env).expect("probe parent venv"));
}

/// A plain file where a venv belongs is a crash leftover, never a venv: `ensure_env` replaces it
/// with a subvolume instead of failing the start.
#[test]
fn a_plain_file_leftover_is_replaced_by_a_subvolume() {
    let run = live_run_root();
    let store = run.join("mount");
    fs::create_dir_all(&store).expect("create mount");
    let engine = BtrfsEngine::new(StoreLayout::new(&store));
    let layout = engine.layout().clone();
    let world = WorldName::parse("leftover").expect("world name");
    let _guard = RunGuard {
        engine: engine.clone(),
        world: world.clone(),
        run: run.clone(),
        unlink: Vec::new(),
    };
    engine.create_world(&world).expect("create world");

    let leftover = layout.world_env(&world, "dev");
    fs::create_dir_all(layout.world_envs(&world)).expect("envs dir");
    fs::write(&leftover, "half-written\n").expect("plain crash leftover");

    let env = engine
        .ensure_env(&world, "dev")
        .expect("a plain leftover is replaced, not fatal");
    assert_eq!(env, leftover);
    assert!(
        is_subvolume_path(&env).expect("probe venv"),
        "the leftover is now a subvolume"
    );
}

/// Services of one image start in the same instant and each resolves the venv, so concurrent
/// `ensure_env` calls for one `(world, image)` must all succeed on one shared subvolume.
#[test]
fn concurrent_ensure_env_adopts_one_subvolume() {
    const CALLERS: usize = 8;
    let run = live_run_root();
    let store = run.join("mount");
    fs::create_dir_all(&store).expect("create mount");
    let engine = BtrfsEngine::new(StoreLayout::new(&store));
    let layout = engine.layout().clone();
    let world = WorldName::parse("race").expect("world name");
    let _guard = RunGuard {
        engine: engine.clone(),
        world: world.clone(),
        run: run.clone(),
        unlink: Vec::new(),
    };
    engine.create_world(&world).expect("create world");

    let barrier = Barrier::new(CALLERS);
    let results = thread::scope(|scope| {
        let handles: Vec<_> = (0..CALLERS)
            .map(|_| {
                let engine = engine.clone();
                let world = world.clone();
                let barrier = &barrier;
                scope.spawn(move || {
                    barrier.wait();
                    engine.ensure_env(&world, "dev")
                })
            })
            .collect();
        handles
            .into_iter()
            .map(|handle| handle.join().expect("caller thread must not panic"))
            .collect::<Vec<_>>()
    });

    let env = layout.world_env(&world, "dev");
    for result in &results {
        match result {
            Ok(path) => assert_eq!(path, &env, "every caller resolves the same venv"),
            Err(err) => panic!("concurrent ensure_env must adopt the winner's subvolume: {err:?}"),
        }
    }
    assert!(
        is_subvolume_path(&env).expect("probe venv"),
        "the shared venv is one subvolume"
    );

    engine.drop_world(&world).expect("drop world");
    assert!(!layout.world(&world).exists());
}
