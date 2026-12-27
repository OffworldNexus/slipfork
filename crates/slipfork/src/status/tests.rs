//! The status tree's owner notes: a fork's identities follow its lineage, unstyled without colour,
//! and the `--json` object names them on every fork, even when the list is empty.

use std::path::Path;

use crate::ps::{PsReply, PsWorld};

use super::{Options, render};

fn fork(identities: Option<Vec<String>>) -> PsWorld {
    let mut world = PsWorld::stopped(
        Path::new("/var/tmp/demo/.forks/add-search"),
        "add-search--demo",
        Some("add-search"),
    );
    world.lineage = vec!["demo".to_owned()];
    world.identities = identities;
    world
}

fn root_with(child: PsWorld) -> PsReply {
    let mut root = PsWorld::stopped(Path::new("/var/tmp/demo"), "demo", None);
    root.forks = vec![child];
    PsReply { worlds: vec![root] }
}

#[test]
fn a_forks_identities_follow_its_lineage_in_plain_text() {
    let identities = vec!["@xowap".to_owned(), "@acme/platform".to_owned()];
    let text = render(&root_with(fork(Some(identities))), &Options::new(false));
    let line = text
        .lines()
        .find(|line| line.contains("add-search"))
        .expect("the fork row is printed");
    assert!(line.contains("← demo  as @xowap, @acme/platform"), "{line}");
    assert!(!text.contains('\x1b'), "no escapes without colour: {text}");
}

#[test]
fn an_empty_identity_list_prints_nothing_and_json_still_names_it() {
    let text = render(&root_with(fork(Some(Vec::new()))), &Options::new(false));
    assert!(!text.contains(" as "), "{text}");

    let child = serde_json::to_value(fork(Some(Vec::new()))).expect("the fork encodes");
    assert_eq!(child["identities"], serde_json::json!([]));

    let root = serde_json::to_value(PsWorld::stopped(Path::new("/var/tmp/demo"), "demo", None))
        .expect("the root encodes");
    assert!(root.get("identities").is_none(), "{root}");
}
