use std::fs;
use std::path::{Path, PathBuf};

use tempfile::{Builder, TempDir};

use crate::error::Error;
use crate::layout::{ForkName, StoreLayout, WorldName};

use super::{
    ProjectScope, checkout_chain, fork_checkout, fork_family, fork_under, project_dir, project_root,
};

/// Real disk scratch space; `/tmp` is RAM-backed and must never hold a family tree.
fn scratch(prefix: &str) -> TempDir {
    Builder::new()
        .prefix(prefix)
        .tempdir_in("/var/tmp")
        .expect("create a disk temp directory")
}

fn root_project(base: &Path, name: &str) -> PathBuf {
    let root = base.join(name);
    fs::create_dir_all(&root).expect("create the project root");
    fs::write(root.join("Forkfile"), "# forkfile: 0.1\n").expect("seed the Forkfile");
    root
}

fn name(raw: &str) -> ForkName {
    ForkName::parse(raw).expect("valid fork name")
}

#[test]
fn project_dir_is_the_nearest_marker_or_the_fork_checkout_above_cwd() {
    let tmp = scratch("slipfork-layout-project-dir");
    let root = root_project(tmp.path(), "notes");
    let api = root.join("api");
    let deep = api.join("src/deep");
    fs::create_dir_all(&deep).expect("create a subfolder of the project");

    assert_eq!(project_dir(&deep), Some(root.clone()), "the ancestor wins");
    assert_eq!(project_dir(&root), Some(root.clone()));

    fs::write(api.join("Forkfile"), "# forkfile: 0.1\n").expect("seed a nested Forkfile");
    assert_eq!(
        project_dir(&deep),
        Some(api.clone()),
        "the nearest Forkfile wins"
    );
    match ProjectScope::resolve(&deep) {
        ProjectScope::Root { root: found, .. } => assert_eq!(found, api),
        other => panic!("expected the nested project root, got {other:?}"),
    }

    let checkout = root.join(".forks/f1");
    let inside = checkout.join("api/src");
    fs::create_dir_all(&inside).expect("create a fork checkout");
    assert_eq!(
        project_dir(&inside),
        Some(checkout.clone()),
        "a fork checkout is its own project"
    );
    match ProjectScope::resolve(&inside) {
        ProjectScope::Fork { path, world, .. } => {
            assert_eq!(path, checkout);
            assert_eq!(world, "f1--notes", "the family root names the fork's world");
        }
        other => panic!("expected the fork checkout, got {other:?}"),
    }

    let bare = tmp.path().join("bare/dir");
    fs::create_dir_all(&bare).expect("create a markerless folder");
    assert_eq!(
        project_dir(&bare),
        None,
        "no marker above a markerless folder"
    );
    assert!(matches!(ProjectScope::resolve(&bare), ProjectScope::None));
}

#[test]
fn flat_checkout_resolves_the_family_root() {
    let tmp = scratch("slipfork-layout-flat");
    let root = root_project(tmp.path(), "a");
    let checkout = root.join(".forks/f1");
    fs::create_dir_all(&checkout).expect("create the flat checkout");

    assert_eq!(fork_checkout(&checkout), Some((root.clone(), name("f1"))));
    assert_eq!(
        fork_checkout(&root),
        None,
        "a plain root is never a checkout"
    );
    assert_eq!(project_root(&checkout), Some(root.clone()));
    assert_eq!(project_root(&root), Some(root.clone()));
    assert_eq!(
        StoreLayout::project_fork(&checkout, &name("f2")),
        root.join(".forks/f2"),
        "a fork of a fork lands flat beside its parent"
    );

    let world = WorldName::parse("f1--a").expect("valid world id");
    let family = fork_family(&checkout, &world).expect("resolve the flat family");
    assert_eq!(family.root, root);
    assert_eq!(
        family.root_world,
        WorldName::parse("a").expect("root world")
    );
    assert_eq!(family.parent, world);

    let root_world = WorldName::parse("a").expect("root world");
    let family = fork_family(&root, &root_world).expect("resolve at the root");
    assert_eq!(family.root, root);
    assert_eq!(family.parent, root_world);
    assert_eq!(family.root_world, root_world);
}

#[test]
fn legacy_nested_tree_climbs_to_the_outermost_root() {
    let tmp = scratch("slipfork-layout-nested");
    let root = root_project(tmp.path(), "a");
    let first = root.join(".forks/f1");
    let second = first.join(".forks/f2");
    fs::create_dir_all(second.join("src")).expect("create the legacy nested tree");

    assert_eq!(fork_checkout(&second), Some((root.clone(), name("f2"))));
    assert_eq!(fork_checkout(&first), Some((root.clone(), name("f1"))));
    assert_eq!(project_root(&second), Some(root.clone()));

    assert_eq!(
        fork_under(&root, &second.join("src")),
        Some((second.clone(), name("f2"))),
        "fork_under returns the deepest existing checkout"
    );
    assert_eq!(
        fork_under(&root, &first.join("src")),
        Some((first.clone(), name("f1")))
    );
    assert_eq!(fork_under(&root, &root), None);

    let world = WorldName::parse("f2--a").expect("valid world id");
    let family = fork_family(&second, &world).expect("resolve the nested family");
    assert_eq!(family.root, root);
    assert_eq!(
        family.root_world,
        WorldName::parse("a").expect("root world")
    );

    let legacy = WorldName::parse("f2--f1--a").expect("a valid world id string");
    assert!(
        matches!(
            fork_family(&second, &legacy),
            Err(Error::ForeignFamily { .. })
        ),
        "a legacy compounded id never resolves to a new nested family"
    );
    let mismatched = WorldName::parse("other--a").expect("valid world id");
    assert!(
        matches!(
            fork_family(&second, &mismatched),
            Err(Error::ForeignFamily { .. })
        ),
        "a foreign world id fails closed with the dedicated error"
    );
}

#[test]
fn checkout_chain_walks_flat_and_legacy_hops_root_first() {
    let tmp = scratch("slipfork-layout-chain");
    let root = root_project(tmp.path(), "a");
    let flat = root.join(".forks/f1");
    let nested = flat.join(".forks/f2");
    fs::create_dir_all(&nested).expect("create the legacy nested tree");

    assert_eq!(checkout_chain(&root), vec![(root.clone(), None)]);
    assert_eq!(
        checkout_chain(&flat),
        vec![(root.clone(), None), (flat.clone(), Some(name("f1")))]
    );
    assert_eq!(
        checkout_chain(&nested),
        vec![
            (root.clone(), None),
            (flat.clone(), Some(name("f1"))),
            (nested.clone(), Some(name("f2"))),
        ],
        "a legacy nested tree keeps every hop, root first"
    );
    assert_eq!(
        checkout_chain(&nested.join("src")),
        vec![(nested.join("src"), None)],
        "a directory below a checkout is itself a plain project"
    );
}

#[test]
fn fork_names_reserve_the_world_separator() {
    assert!(ForkName::parse("x--y").is_err());
    assert!(ForkName::parse("x-y").is_ok());
    assert!(WorldName::parse("x--y").is_ok(), "world ids keep `--`");
}

#[test]
fn a_markerless_root_is_its_own_family() {
    let tmp = scratch("slipfork-layout-bare");
    let bare = tmp.path().join("bare");
    fs::create_dir_all(&bare).expect("create a markerless project");
    let world = WorldName::parse("bare").expect("valid world");
    let family = fork_family(&bare, &world).expect("resolve a markerless root");
    assert_eq!(family.root, bare);
    assert_eq!(family.root_world, world);
    assert_eq!(family.parent, world);
}
