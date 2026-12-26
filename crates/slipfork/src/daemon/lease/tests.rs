//! Lease unit tests: the head is stable, edits move it, and the lease round-trips.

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
    let error =
        desired_for(root.path(), &world).expect_err("an unreadable manifest must fail the head");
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
    fs::create_dir_all(store.join("worlds").join(world.as_str())).expect("create the world dir");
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
