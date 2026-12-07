//! `flush_store` is one `syncfs(2)` on a single descriptor. It must be idempotent and must never
//! mutate the store it flushes: repeated calls leave the `.slipfork-store` tree byte-for-byte and
//! attribute-for-attribute identical. Wall-clock time is host-load dependent and is reported only.
//!
//! The scratch store lives on `/var/tmp` (disk, never RAM `/tmp`); `syncfs` works on any
//! filesystem, so this needs no Btrfs mount and fakes no engine.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use slipfork_world::{BtrfsEngine, StoreLayout};

fn scratch() -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock reads after the epoch")
        .as_nanos();
    let root =
        PathBuf::from("/var/tmp").join(format!("slipfork-flush-{}-{nanos}", std::process::id()));
    fs::create_dir_all(root.join(".slipfork-store/worlds/app_db"))
        .expect("create the scratch store");
    root
}

/// One store entry as observable from userspace: path relative to the store, kind, size, mtime,
/// and the contents of regular files.
#[derive(Debug, PartialEq, Eq)]
struct Entry {
    path: PathBuf,
    kind: &'static str,
    len: u64,
    mtime: SystemTime,
    contents: Option<Vec<u8>>,
}

/// Walks `store` without following symlinks and returns every entry sorted by path.
fn snapshot(store: &Path) -> Vec<Entry> {
    let mut entries = Vec::new();
    walk(store, store, &mut entries);
    entries.sort_by(|a, b| a.path.cmp(&b.path));
    entries
}

fn walk(root: &Path, dir: &Path, out: &mut Vec<Entry>) {
    for item in fs::read_dir(dir).expect("read a store directory") {
        let path = item.expect("read a store entry").path();
        let meta = fs::symlink_metadata(&path).expect("stat a store entry");
        let file_type = meta.file_type();
        let (kind, contents) = if file_type.is_dir() {
            ("dir", None)
        } else if file_type.is_symlink() {
            ("symlink", None)
        } else if file_type.is_file() {
            ("file", Some(fs::read(&path).expect("read a store file")))
        } else {
            ("other", None)
        };
        out.push(Entry {
            path: path
                .strip_prefix(root)
                .expect("entry lies under the store")
                .to_path_buf(),
            kind,
            len: meta.len(),
            mtime: meta.modified().expect("store mtime is readable"),
            contents,
        });
        if file_type.is_dir() {
            walk(root, &path, out);
        }
    }
}

#[test]
fn flush_store_is_idempotent_and_leaves_the_store_untouched() {
    let root = scratch();
    let store = root.join(".slipfork-store");
    let pgdata = store.join("worlds/app_db/base");
    fs::write(&pgdata, b"committed rows").expect("write store data");
    let before = snapshot(&store);
    let engine = BtrfsEngine::new(StoreLayout::at(&store));

    let first = Instant::now();
    engine.flush_store().expect("first flush");
    let first_elapsed = first.elapsed();
    assert_eq!(
        snapshot(&store),
        before,
        "the first flush must leave the store untouched"
    );

    let second = Instant::now();
    engine.flush_store().expect("second flush");
    let second_elapsed = second.elapsed();
    assert_eq!(
        snapshot(&store),
        before,
        "a second flush must change nothing observable"
    );

    engine.flush_store().expect("third flush");
    assert_eq!(
        snapshot(&store),
        before,
        "a third flush must change nothing observable"
    );

    assert_eq!(
        fs::read(&pgdata).expect("read flushed data"),
        b"committed rows"
    );
    // Informational only: host load (syncfs queues behind other writers) makes timing unfit to assert.
    eprintln!("syncfs #1 {first_elapsed:?}, #2 {second_elapsed:?} (informational, not asserted)");

    fs::remove_dir_all(&root).expect("remove the scratch store");
}
