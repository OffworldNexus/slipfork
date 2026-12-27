//! The frozen owner record (`specs/03` §7.7) on a real `state.db` under `/var/tmp`: it reads back
//! unchanged after every later write, through the writer and through a fresh reader.

use std::fs::{self, OpenOptions};
use std::os::unix::fs::OpenOptionsExt;

use super::{
    BaselineFile, ForkLedger, ForkRequest, OwnersBaseline, OwnersRecord, RootRequest, StatePaths,
};
use crate::layout::{ForkName, WorldName};

const NOW: i64 = 1_700_000_000_000;

fn lab() -> tempfile::TempDir {
    tempfile::Builder::new()
        .tempdir_in("/var/tmp")
        .expect("a disk lab directory")
}

fn writer(state: &StatePaths) -> ForkLedger {
    fs::create_dir_all(&state.state_dir).expect("state dir");
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(state.state_dir.join("daemon.lock"))
        .expect("daemon lock");
    ForkLedger::open_writer(state.clone(), lock).expect("the single writer opens")
}

fn frozen() -> OwnersRecord {
    OwnersRecord {
        path: Some(".github/CODEOWNERS".to_owned()),
        text: Some("/Forkfile @xowap @acme/platform\n".to_owned()),
        identities: vec!["@xowap".to_owned(), "@acme/platform".to_owned()],
        baseline: Some(OwnersBaseline {
            head: Some("3f2a".to_owned()),
            files: vec![BaselineFile {
                path: "Forkfile".to_owned(),
                blob: Some("9c1d".to_owned()),
            }],
        }),
    }
}

#[test]
fn the_owner_record_is_frozen_at_creation_and_reads_back_after_later_writes() {
    let dir = lab();
    let state = StatePaths::new(dir.path().join("state"));
    let ledger = writer(&state);
    let root = ledger
        .register_root(RootRequest {
            name: WorldName::parse("demo").expect("world name"),
            checkout_path: dir.path().join("demo"),
            store_root: dir.path().join("store"),
            now_ms: NOW,
        })
        .expect("root registers");
    let request = |name: &str| ForkRequest {
        root_id: root.id,
        parent_id: root.id,
        name: ForkName::parse(name).expect("fork name"),
        runtime_dir: dir.path().join("run"),
        branch: name.to_owned(),
        now_ms: NOW,
    };
    let owned = ledger
        .begin_fork_with_owners(request("add-search"), frozen())
        .expect("the owned fork is created");
    let plain = ledger
        .begin_fork(request("plain"))
        .expect("a fork without a record is created");

    ledger
        .mark_stopped(owned.world_id, NOW + 1)
        .expect("the fork stops");
    ledger
        .mark_broken(owned.world_id, "checkout moved", NOW + 2)
        .expect("the fork is marked broken");

    let expected = frozen();
    let read = |rows: Vec<super::ForkOwners>, world_id: i64| {
        rows.into_iter()
            .find(|row| row.world_id == world_id)
            .expect("the fork row is present")
    };
    let kept = read(ledger.fork_owners().expect("owners read"), owned.world_id);
    assert_eq!(kept.identities, expected.identities);
    assert_eq!(kept.path, expected.path);
    assert_eq!(kept.text, expected.text);
    assert_eq!(kept.baseline, expected.baseline);

    let bare = read(ledger.fork_owners().expect("owners read"), plain.world_id);
    assert!(bare.identities.is_empty());
    assert!(bare.path.is_none() && bare.text.is_none() && bare.baseline.is_none());

    drop(ledger);
    let reader = ForkLedger::open_reader(state.state_dir.clone()).expect("reader opens");
    let again = read(reader.fork_owners().expect("owners read"), owned.world_id);
    assert_eq!(again.identities, expected.identities);
    assert_eq!(again.text, expected.text);
    assert_eq!(again.baseline, expected.baseline);
}
#[test]
fn adopting_a_record_fills_a_fork_that_has_none_and_never_overwrites_one() {
    let dir = lab();
    let state = StatePaths::new(dir.path().join("state"));
    let ledger = writer(&state);
    let root = ledger
        .register_root(RootRequest {
            name: WorldName::parse("demo").expect("world name"),
            checkout_path: dir.path().join("demo"),
            store_root: dir.path().join("store"),
            now_ms: NOW,
        })
        .expect("root registers");
    let fork = ledger
        .begin_fork(ForkRequest {
            root_id: root.id,
            name: ForkName::parse("feat").expect("fork name"),
            parent_id: root.id,
            runtime_dir: dir.path().join("run"),
            branch: "feat".to_owned(),
            now_ms: NOW,
        })
        .expect("fork row");

    assert!(
        ledger
            .adopt_owners(fork.world_id, &frozen())
            .expect("the first record is adopted")
    );
    let owners = ledger.fork_owners().expect("owner records");
    assert_eq!(owners[0].identities, frozen().identities);
    assert_eq!(owners[0].path.as_deref(), Some(".github/CODEOWNERS"));
    assert!(
        !ledger
            .adopt_owners(
                fork.world_id,
                &OwnersRecord {
                    identities: vec!["@other".to_owned()],
                    ..OwnersRecord::default()
                },
            )
            .expect("a second adoption is refused without an error"),
        "a fork with a record is never overwritten"
    );
    assert_eq!(
        ledger.fork_owners().expect("owner records")[0].identities,
        frozen().identities
    );
}
