//! The daemon-owned world head and its durable `Lease` (`specs/03-under-the-hood.md` §6.3).
//!
//! The lease is the only owner of "is this world current": `WorldStamp` still carries the
//! hook/PG effect digests, but currentness is `lease.head == planned head`. A planned lease is
//! derived from the sealed `WorldHeads` image keys, so the world node is never synthetic: gc pins
//! exactly the image/seed entries the booted world runs on. No network call and no build happens
//! here; every input is already on disk.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use slipfork_forkfile::ast::Forkfile;
use slipfork_forkfile::{CheckedForkfile, FeatureSet};
use slipfork_world::{
    BtrfsEngine, GC_GRACE_MS, LEASE_FILE, Lease, LeaseEntry, NodeKey, Pin, SnapshotStore,
    StoreLayout, WorldName, WorldPlan,
};

use crate::daemon::Failure;

mod head;
pub(crate) mod setup_writes;
use crate::world::features::WorldFeatures;
use crate::world::{HostEnv, WorldHeads};
use head::spec_head;

/// The named inputs a head digest is built from, keyed by identity (`epoch`, `canonical`,
/// `image|<id>`, `setup|<image>|<dir>|<command>`, `manifest|<dir>`), so a boot can name the one
/// input that moved.
pub(crate) type Parts = BTreeMap<String, String>;

/// One desired head: the canonical spec digest, the `world` key, the paired `world_epoch`, and the
/// named parts the digest is built from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Head {
    pub(crate) spec: String,
    pub(crate) head: NodeKey,
    pub(crate) world_epoch: String,
    pub(crate) parts: Parts,
}

/// A preplanned head plus the exact lease its boot must persist verbatim.
#[derive(Debug)]
pub(crate) struct Planned {
    pub(crate) head: Head,
    pub(crate) lease: Lease,
}

/// `<store>/worlds/<world>/.slipfork-lease.json`.
pub(crate) fn path(store_root: &Path, world: &WorldName) -> PathBuf {
    StoreLayout::at(store_root.to_path_buf())
        .world(world)
        .join(LEASE_FILE)
}

/// Compiles the checkout and derives its stable head spec for `world` from every on-disk input.
///
/// This never reads `WorldHeads`, so it is the cheap drift probe a boot re-runs at `ready`.
pub(crate) fn desired_for(project: &Path, world: &WorldName) -> Result<Head, Failure> {
    let (doc, features, plan) = compile_checkout(project)?;
    spec_head(project, world, &doc, &features, &plan)
}

/// Reads the sealed `WorldHeads` and pairs the head spec with a lease over their image keys.
pub(crate) fn prepare(
    host: &HostEnv,
    project: &Path,
    world: &WorldName,
    origin: Option<&WorldName>,
) -> Result<Planned, Failure> {
    let Head {
        spec,
        world_epoch,
        parts,
        ..
    } = desired_for(project, world)?;
    let heads = WorldHeads::load(&WorldHeads::path(&host.runtime_dir, world))
        .map_err(|message| Failure::new("image-heads", message))?;
    // Every sealed image is one service slot over its own key; no seed head is recorded yet, so
    // `seeds` stays empty until a PG `initdb` node is sealed into `WorldHeads`.
    let services: BTreeMap<String, LeaseEntry> = heads
        .images
        .iter()
        .map(|(id, image)| {
            (
                format!("image:{id}"),
                LeaseEntry {
                    key: image.key,
                    image: image.key,
                },
            )
        })
        .collect();
    let mut lease = Lease {
        v: 1,
        world: world.as_str().to_owned(),
        origin: origin.map_or_else(
            || world.as_str().to_owned(),
            |origin| origin.as_str().to_owned(),
        ),
        world_epoch,
        spec: spec.clone(),
        head: NodeKey::from_digest([0; 32]),
        seeds: Vec::new(),
        services,
        effects: BTreeMap::new(),
    };
    lease.head = lease.derived_head();
    let head = Head {
        spec,
        head: lease.head,
        world_epoch: lease.world_epoch.clone(),
        parts,
    };
    Ok(Planned { head, lease })
}

/// The one checkout `Forkfile` load: read `<project>/Forkfile` and compile it with the folder test.
/// Every daemon and supervisor path shares it; a refusal is the one-line `refusal_line()`.
pub(crate) fn load_checked(project: &Path) -> Result<CheckedForkfile, String> {
    let path = project.join("Forkfile");
    let source = fs::read_to_string(&path).map_err(|error| {
        format!(
            "cannot read `{}`: {error}\nnext: create a Forkfile, then retry",
            path.display()
        )
    })?;
    slipfork_forkfile::compile_in(&source, project)
        .map_err(|diagnostics| diagnostics.refusal_line())
}

/// Compiles the checkout into its `Forkfile`, resolved features, and compiled world plan.
pub(crate) fn compile_checkout(
    project: &Path,
) -> Result<(Forkfile, FeatureSet, WorldPlan), Failure> {
    let checked =
        load_checked(project).map_err(|message| Failure::new("invalid-forkfile", message))?;
    let features = WorldFeatures::load_resolved(project, &checked.document).map_err(|message| {
        Failure::new(
            "feature",
            format!("{message}\nnext: {}", WorldFeatures::REMEDY),
        )
    })?;
    let plan = slipfork_world::world_plan_with(&checked.document, project, &features).map_err(
        |error| {
            Failure::new(
                "forkfile-plan",
                format!("{error}\nnext: fix the Forkfile, then run `slipfork doctor`"),
            )
        },
    )?;
    Ok((*checked.document, features, plan))
}
/// Writes the lease beside its world with tmp + rename; a missing world fails closed.
pub(crate) fn write(store_root: &Path, world: &WorldName, lease: &Lease) -> Result<(), Failure> {
    let world_dir = StoreLayout::at(store_root.to_path_buf()).world(world);
    if !world_dir.is_dir() {
        return Err(Failure::new(
            "world-state",
            format!(
                "world data `{}` is missing\nnext: run `slipfork down`, then `slipfork up`",
                world_dir.display()
            ),
        ));
    }
    lease
        .write_atomic(&path(store_root, world))
        .map_err(|error| {
            Failure::new(
                "lease-write",
                format!("cannot write the world lease: {error}\nnext: retry `slipfork up`"),
            )
        })
}

/// Reads a world's lease; a missing or malformed file is simply "no current head".
pub(crate) fn read(store_root: &Path, world: &WorldName) -> Option<Lease> {
    Lease::read(&path(store_root, world)).ok()
}

/// Removes a lease a failed boot, rollback, or detached world must never leave behind.
pub(crate) fn remove(store_root: &Path, world: &WorldName) {
    let _ = fs::remove_file(path(store_root, world));
}

/// Sweeps unreachable snapshot nodes after a successful plan (24h grace).
///
/// The entry image/seed keys and their record closure are pinned; the synthetic world key is
/// never pinned. A gc error is returned so the caller can trace it instead of hiding it.
pub(crate) fn collect_garbage(
    host: &HostEnv,
    project: &Path,
    lease: Option<&Lease>,
) -> Result<(), String> {
    let root = host.store_root_for(project);
    let layout = StoreLayout::at(root.clone());
    if !layout.snapshots_root().is_dir() {
        return Ok(());
    }
    let engine = BtrfsEngine::new(StoreLayout::at(root));
    let store = SnapshotStore::new(&layout, &engine);
    let pins: Vec<Pin> = lease
        .map(|lease| {
            lease
                .gc_mark()
                .into_iter()
                .map(|key| Pin::new(key, BTreeSet::from([key])))
                .collect()
        })
        .unwrap_or_default();
    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| {
            u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX)
        });
    store
        .gc(now_ms, GC_GRACE_MS, &pins)
        .map_err(|error| error.to_string())?;
    Ok(())
}

/// `<fork>--<world>` leases its parent world as `origin`; every other world is its own origin.
impl crate::daemon::lifecycle::core::Core {
    /// Deletes a lease whose world failed to boot, was detached, or was dropped.
    ///
    /// The store is the world's recorded one, never a fresh mount-derived store: an adopted
    /// checkout keeps its lease (and the world data it pins) in the original store.
    pub(crate) fn remove_lease(&self, project: &Path, world: &str) {
        if let Ok(world) = WorldName::parse(world) {
            remove(&self.store_root(project), &world);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::fs;

    use slipfork_world::{Lease, NodeKey, WorldName};

    use super::{desired_for, read, remove, write};
    use crate::world::features::WorldFeatures;

    const FORKFILE: &str = "# forkfile: 0.1\n\nfeatures {\n  dev\n  mail\n}\n\nimage app . {\n  dockerfile Dockerfile\n  service web {\n    port 8080\n    route /\n    run: sleep 3600\n  }\n}\n";

    /// The shared checkout load refuses a missing `./<id>` folder with the one-line error, and passes
    /// once the folder exists.
    #[test]
    fn load_checked_refuses_a_missing_image_folder_on_the_one_line_error() {
        let root = temp("slipfork-lease-load");
        fs::write(
            root.path().join("Forkfile"),
            "# forkfile: 0.1\n\nimage api {\n  service api {\n    port 8000\n  }\n}\n",
        )
        .expect("write the Forkfile");

        let Err(message) = super::load_checked(root.path()) else {
            panic!("the missing ./api folder must refuse the checkout");
        };
        assert_eq!(
            message,
            "Forkfile:3:7: image `api` has no folder `./api`\nnext: create ./api, or name the folder: image api <dir> {"
        );
        fs::create_dir(root.path().join("api")).expect("create ./api");
        assert!(super::load_checked(root.path()).is_ok());
    }

    fn temp(prefix: &str) -> tempfile::TempDir {
        tempfile::Builder::new()
            .prefix(prefix)
            .tempdir_in("/var/tmp")
            .expect("create a disk temp directory")
    }

    fn project(prefix: &str) -> (tempfile::TempDir, WorldName) {
        let root = temp(prefix);
        fs::write(root.path().join("Forkfile"), FORKFILE).expect("write Forkfile");
        fs::write(
            root.path().join("Dockerfile"),
            "FROM scratch\nCOPY seed.txt /seed.txt\n",
        )
        .expect("write Dockerfile");
        fs::write(root.path().join("seed.txt"), "one").expect("write the copied context");
        (root, WorldName::parse("demo").expect("valid world name"))
    }

    /// An unchanged tree re-plans to the exact same head, so `up` stays Idle.
    #[test]
    fn an_unchanged_plan_keeps_the_same_head() {
        let (root, world) = project("slipfork-head-stable");
        let first = desired_for(root.path(), &world).expect("head the project");
        assert_eq!(
            first,
            desired_for(root.path(), &world).expect("re-head the project"),
            "an unchanged plan keeps its head"
        );
    }

    /// A `Dockerfile` or copied-context edit changes the head and forces a rebuild.
    #[test]
    fn dockerfile_and_copied_context_edits_change_the_head() {
        let (root, world) = project("slipfork-head-images");
        let first = desired_for(root.path(), &world).expect("head the project");
        fs::write(
            root.path().join("Dockerfile"),
            "FROM scratch\nCOPY seed.txt /seed.txt\nRUN echo two\n",
        )
        .expect("edit the Dockerfile");
        let edited = desired_for(root.path(), &world).expect("head after the edit");
        assert_ne!(first, edited, "a Dockerfile edit must change the head");
        fs::write(root.path().join("seed.txt"), "two").expect("edit the copied context");
        assert_ne!(
            edited,
            desired_for(root.path(), &world).expect("head after the context edit"),
            "a copied-context edit must change the head"
        );
    }

    /// A feature-set or route edit changes the head without touching a Dockerfile.
    #[test]
    fn feature_and_route_edits_change_the_head() {
        let (root, world) = project("slipfork-head-decl");
        let first = desired_for(root.path(), &world).expect("head the project");
        WorldFeatures::new(true, Vec::new())
            .save(root.path())
            .expect("persist a feature reset");
        let featured = desired_for(root.path(), &world).expect("head after the feature edit");
        assert_ne!(first, featured, "a feature edit must change the head");
        fs::write(
            root.path().join("Forkfile"),
            FORKFILE.replace("route /", "route /api"),
        )
        .expect("edit the route");
        assert_ne!(
            featured,
            desired_for(root.path(), &world).expect("head after the route edit"),
            "a route edit must change the head"
        );
    }

    /// `.git` is build-tool state: it never enters a head.
    #[test]
    fn git_metadata_changes_never_change_the_head() {
        let (root, world) = project("slipfork-head-git");
        let first = desired_for(root.path(), &world).expect("head the project");
        fs::create_dir_all(root.path().join(".git")).expect("create .git");
        fs::write(root.path().join(".git/HEAD"), "ref: refs/heads/main\n").expect("write HEAD");
        assert_eq!(
            first,
            desired_for(root.path(), &world).expect("head after the git edit"),
            "only `.git` changed, so the head is stable"
        );
    }

    /// A checkout `uv.lock` edit (a host `uv add`) moves the head, so `up` re-runs the pod setup;
    /// the same lock again restores the original head.
    #[test]
    fn a_uv_lock_edit_moves_the_head_and_restoring_it_restores_the_head() {
        let root = temp("slipfork-head-uvlock");
        fs::write(
            root.path().join("Forkfile"),
            "# forkfile: 0.1\n\nimage app . {\n  dockerfile Dockerfile\n  service web {\n    port 8080\n    route /\n    run: @uv run granian --interface wsgi app:app\n  }\n}\n",
        )
        .expect("write Forkfile");
        fs::write(
            root.path().join("Dockerfile"),
            "FROM scratch\nCOPY seed.txt /seed.txt\n",
        )
        .expect("write Dockerfile");
        fs::write(root.path().join("seed.txt"), "one").expect("write the copied context");
        fs::write(
            root.path().join("pyproject.toml"),
            "[project]\nname = \"gs\"\n",
        )
        .expect("write pyproject");
        fs::write(root.path().join("uv.lock"), "version = 1\n").expect("write uv.lock");
        let world = WorldName::parse("demo").expect("valid world name");
        let locked = desired_for(root.path(), &world).expect("head the locked project");
        assert_eq!(
            locked,
            desired_for(root.path(), &world).expect("re-head the locked project"),
            "an unchanged uv.lock keeps the head"
        );
        fs::write(
            root.path().join("uv.lock"),
            "version = 1\n[[package]]\nname = \"granian\"\n",
        )
        .expect("edit uv.lock");
        let added = desired_for(root.path(), &world).expect("head after uv add");
        assert_ne!(locked, added, "a host `uv add` must move the head");
        fs::write(root.path().join("uv.lock"), "version = 1\n").expect("restore uv.lock");
        assert_eq!(
            locked,
            desired_for(root.path(), &world).expect("head after restoring uv.lock"),
            "restoring the lockfile restores the head"
        );
    }

    /// A workspace `pyproject.toml` above the image directory is outside that image's build context,
    /// yet `uv sync` reads it, so an edit there must still move the head.
    #[test]
    fn a_workspace_manifest_outside_the_image_context_moves_the_head() {
        let root = temp("slipfork-head-manifest");
        fs::create_dir_all(root.path().join("api")).expect("api directory");
        fs::write(
            root.path().join("Forkfile"),
            "# forkfile: 0.1\n\nimage app ./api {\n  dockerfile Dockerfile\n  service web {\n    port 8080\n    route /\n    run: @uv run granian --interface wsgi app:app\n  }\n}\n",
        )
        .expect("write Forkfile");
        fs::write(
            root.path().join("api/Dockerfile"),
            "FROM scratch\nCOPY seed.txt /seed.txt\n",
        )
        .expect("write Dockerfile");
        fs::write(root.path().join("api/seed.txt"), "one").expect("write the copied context");
        fs::write(
            root.path().join("pyproject.toml"),
            "[project]\nname = \"gs\"\n",
        )
        .expect("write the workspace manifest");
        fs::write(root.path().join("uv.lock"), "version = 1\n").expect("write uv.lock");
        let world = WorldName::parse("demo").expect("valid world name");
        let locked = desired_for(root.path(), &world).expect("head the locked workspace");
        fs::write(
            root.path().join("pyproject.toml"),
            "[project]\nname = \"gs\"\ndependencies = [\"granian\"]\n",
        )
        .expect("edit the workspace manifest");
        assert_ne!(
            locked,
            desired_for(root.path(), &world).expect("head after a manifest edit"),
            "a workspace pyproject.toml outside the image context must move the head"
        );
    }

    /// A workspace manifest that exists but cannot be read fails the head: an unreadable input must
    /// never hash as absent, or a broken checkout would keep a head that no longer describes it.
    #[test]
    fn an_unreadable_workspace_manifest_fails_the_head() {
        let root = temp("slipfork-head-unreadable");
        fs::write(
            root.path().join("Forkfile"),
            "# forkfile: 0.1\n\nimage app . {\n  dockerfile Dockerfile\n  service web {\n    port 8080\n    route /\n    run: @uv run granian --interface wsgi app:app\n  }\n}\n",
        )
        .expect("write Forkfile");
        fs::write(root.path().join("Dockerfile"), "FROM scratch\n").expect("write Dockerfile");
        fs::write(root.path().join("uv.lock"), "version = 1\n").expect("write uv.lock");
        fs::create_dir(root.path().join("pyproject.toml"))
            .expect("a directory where the manifest belongs cannot be read as a file");
        let world = WorldName::parse("demo").expect("valid world name");
        let error = desired_for(root.path(), &world)
            .expect_err("an unreadable manifest must fail the head");
        assert_eq!(error.code, "lease-head", "{}", error.message);
    }

    /// A fork world has its own head even when it shares the parent's bytes.
    #[test]
    fn a_fork_world_head_differs_from_its_parent() {
        let (root, parent) = project("slipfork-head-fork");
        let fork = WorldName::parse("feat-auth--demo").expect("valid fork world");
        assert_ne!(
            desired_for(root.path(), &parent).expect("parent head"),
            desired_for(root.path(), &fork).expect("fork head"),
            "the fork's world id is part of its head"
        );
    }

    /// The lease round-trips atomically, derives its own world key, and is deleted on rollback.
    #[test]
    fn a_lease_round_trips_and_is_deleted() {
        let (root, world) = project("slipfork-head-lease");
        let store = root.path().join("store");
        fs::create_dir_all(store.join("worlds").join(world.as_str()))
            .expect("create the world dir");
        let desired = desired_for(root.path(), &world).expect("head the project");
        let image = NodeKey::from_digest([7; 32]);
        let mut lease = Lease {
            v: 1,
            world: world.as_str().to_owned(),
            origin: world.as_str().to_owned(),
            world_epoch: desired.world_epoch,
            spec: desired.spec,
            head: NodeKey::from_digest([0; 32]),
            seeds: Vec::new(),
            services: BTreeMap::from([(
                "image:app".to_owned(),
                slipfork_world::LeaseEntry { key: image, image },
            )]),
            effects: BTreeMap::new(),
        };
        lease.head = lease.derived_head();
        write(&store, &world, &lease).expect("write the lease");
        let read_back = read(&store, &world).expect("read the lease back");
        assert_eq!(read_back, lease);
        assert_eq!(read_back.world, world.as_str());
        assert_eq!(read_back.origin, world.as_str());
        assert!(
            read_back.is_consistent(),
            "the daemon-written lease derives its own head"
        );
        remove(&store, &world);
        assert!(read(&store, &world).is_none(), "rollback deletes the lease");
    }
}
