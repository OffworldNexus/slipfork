//! Real-disk checks of the held folder: links refused at every component, writes never through one.

use std::fs;
use std::io::Read;
use std::os::unix::fs::symlink;
use std::path::Path;

use tempfile::TempDir;

use super::{HeldFolder, HeldKind, leaves_folder};

/// A project on real disk with a real `app/nested/file`, beside a folder of the same shape.
fn lab() -> (TempDir, HeldFolder) {
    let root = TempDir::new_in("/var/tmp").expect("disk-backed lab");
    for side in ["project", "beside"] {
        let nested = root.path().join(side).join("app/nested");
        fs::create_dir_all(&nested).expect("create the nested folder");
        fs::write(nested.join("file"), side).expect("write the nested file");
    }
    let held = HeldFolder::open(&root.path().join("project")).expect("hold the project");
    (root, held)
}

/// A folder in the middle of a path, replaced by a link to a folder of the same shape, is refused
/// by every access, and nothing is created or removed on the other side of the link.
#[test]
fn a_linked_intermediate_folder_is_refused_by_every_access() {
    let (root, held) = lab();
    let app = root.path().join("project/app");
    let beside = root.path().join("beside/app");
    assert_eq!(
        held.read(Path::new("app/nested/file"))
            .expect("a real path"),
        b"project"
    );
    fs::rename(&app, root.path().join("project/app-real")).expect("move the folder aside");
    // An absolute link, a relative one that leaves, and one that stays inside the project.
    for target in [
        beside.as_path(),
        Path::new("../beside/app"),
        Path::new("app-real"),
    ] {
        symlink(target, &app).expect("link the folder");
        let file = Path::new("app/nested/file");
        let made = Path::new("app/nested/made");
        let refusals = [
            ("read", held.read(file).map(drop)),
            ("entry", held.entry(file).map(drop)),
            ("folder", held.folder(Path::new("app/nested")).map(drop)),
            ("entries", held.entries(Path::new("app/nested")).map(drop)),
            ("probe", held.probe(file)),
            ("ensure", held.ensure(made).map(drop)),
            ("create_file", held.create_file(made).map(drop)),
            ("create_link", held.create_link(made, Path::new("x"))),
        ];
        for (access, outcome) in refusals {
            let error = outcome.expect_err(access);
            assert!(leaves_folder(&error), "{access} via {target:?}: {error}");
        }
        fs::remove_file(&app).expect("drop the link");
    }
    assert_eq!(
        fs::read_dir(beside.join("nested"))
            .expect("list the folder beside the project")
            .count(),
        1,
        "nothing is created through a link"
    );
}

/// A folder held before its path became a link keeps reading the folder that was opened.
#[test]
fn a_held_folder_outlives_its_path() {
    let (root, held) = lab();
    let nested = held.folder(Path::new("app/nested")).expect("hold nested");
    let app = root.path().join("project/app");
    fs::rename(&app, root.path().join("project/app-real")).expect("move the folder aside");
    symlink(root.path().join("beside/app"), &app).expect("link the folder");
    assert_eq!(nested.read(Path::new("file")).expect("read"), b"project");
    let names: Vec<_> = nested
        .entries(Path::new(""))
        .expect("list the held folder")
        .into_iter()
        .map(|(name, _)| name)
        .collect();
    assert_eq!(names, ["file"]);
}

/// The entry itself may be a link and is returned as one; a path out of the folder is refused.
#[test]
fn a_link_is_an_entry_and_a_path_out_is_refused() {
    let (_root, held) = lab();
    held.create_link(Path::new("app/link"), Path::new("/no/such/target"))
        .expect("create a link");
    let entry = held.entry(Path::new("app/link")).expect("open the link");
    assert!(
        matches!(&entry.kind, HeldKind::Link(target) if target == Path::new("/no/such/target"))
    );
    assert!(entry.metadata.is_symlink());
    for out in ["../beside/app/nested/file", "/etc/hostname"] {
        let error = held.read(Path::new(out)).expect_err(out);
        assert!(leaves_folder(&error), "{out}: {error}");
    }
    assert_eq!(
        held.read(Path::new("app/../app/nested/file"))
            .expect("a `..` that stays inside"),
        b"project"
    );
}

/// `linked_file` follows a relative link inside the folder and refuses one that leaves it.
#[test]
fn a_linked_file_must_stay_inside() {
    let (root, held) = lab();
    let project = root.path().join("project");
    symlink("app/nested/file", project.join("inside")).expect("link inside");
    symlink("../beside/app/nested/file", project.join("outside")).expect("link outside");
    let mut text = String::new();
    held.linked_file(Path::new("inside"))
        .expect("a link inside")
        .expect("a regular file")
        .read_to_string(&mut text)
        .expect("read it");
    assert_eq!(text, "project");
    let error = held.linked_file(Path::new("outside")).expect_err("outside");
    assert!(leaves_folder(&error), "{error}");
    for none in ["app", "missing", "app/nested/file/below"] {
        assert!(held.linked_file(Path::new(none)).expect(none).is_none());
    }
    // A setup node whose lockfile is a link out of the project settles exactly as if that lockfile
    // were absent: the link is never read, so both stamps match.
    fs::write(root.path().join("beside/uv.lock"), "version = 1\n")
        .expect("the lockfile beside the project");
    symlink("../beside/uv.lock", project.join("uv.lock")).expect("link the lockfile out");
    let doc = slipfork_forkfile::parse(
        "# forkfile: 0.1\n\nimage app . {\n  service web {\n    run: @uv run app\n  }\n}\n",
    )
    .expect("the uv service parses");
    let node = slipfork_forkfile::boot::boot_plan_with(&doc, &held, &doc.default_features()).nodes
        [0]
    .clone();
    let linked = node.settled(&held).stamp;
    fs::remove_file(project.join("uv.lock")).expect("drop the link");
    let absent = node.settled(&held).stamp;
    assert_eq!(linked, absent, "a linked lockfile is read as absent");
}

/// The helper every caller reads `Forkfile` through: a plain file reads, and a link out of the
/// project is refused rather than followed.
#[test]
fn a_linked_forkfile_outside_the_project_is_refused() {
    let (root, _) = lab();
    let project = root.path().join("project");
    fs::write(project.join("Forkfile"), "# forkfile: 0.1\n").expect("a project Forkfile");
    assert!(
        super::read_project_forkfile(&project).is_ok(),
        "a plain Forkfile reads"
    );
    fs::remove_file(project.join("Forkfile")).expect("drop the plain Forkfile");
    fs::write(root.path().join("beside/Forkfile"), "# forkfile: 0.1\n")
        .expect("the Forkfile beside the project");
    symlink("../beside/Forkfile", project.join("Forkfile")).expect("link the Forkfile out");
    assert!(
        super::read_project_forkfile(&project).is_err(),
        "a linked Forkfile is refused"
    );
}

/// `replace` never writes through a link, at the file's name or at its staged name.
#[test]
fn replace_writes_a_fresh_file_over_a_link() {
    let (root, held) = lab();
    let state = held.ensure(Path::new("state")).expect("create the folder");
    let kept = root.path().join("beside/app/nested/file");
    let shown = root.path().join("project/state");
    symlink(&kept, shown.join("record")).expect("link the record");
    symlink(&kept, shown.join("record.tmp")).expect("link the staged record");
    state
        .replace("record", b"fresh")
        .expect("replace the record");
    assert_eq!(fs::read(&kept).expect("read beside"), b"beside");
    assert_eq!(state.read(Path::new("record")).expect("read"), b"fresh");
    assert!(!shown.join("record.tmp").exists());
    assert!(state.replace("../record", b"x").is_err());
    state.remove("record").expect("remove the record");
    assert!(!shown.join("record").exists());
}
