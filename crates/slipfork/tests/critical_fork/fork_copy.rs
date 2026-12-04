//! A plain checkout forks by copy and the source checkout is never touched.

use super::*;

pub(super) fn body() {
    let _guard = LAB_LOCK.lock().unwrap_or_else(|error| error.into_inner());
    let lab = ForkLab::plain();

    let up = lab.run(&["up"]);
    assert!(
        up.status.success(),
        "up a plain checkout: {}",
        String::from_utf8_lossy(&up.stderr)
    );
    let up_out = String::from_utf8_lossy(&up.stdout);
    assert!(
        up_out.contains("✓ Ready -> http://plaindemo.localhost"),
        "the plain checkout must boot behind its own URL:\n{up_out}"
    );

    let project_before = fs::metadata(&lab.project).expect("stat the plain checkout");
    let marker_before = fs::metadata(lab.project.join("marker.txt")).expect("stat marker.txt");
    let forkfile_before = fs::metadata(lab.project.join("Forkfile")).expect("stat Forkfile");

    let fork = lab.run(&["fork", "feat-plain", "--json"]);
    assert!(
        fork.status.success(),
        "fork a plain checkout: {}",
        String::from_utf8_lossy(&fork.stderr)
    );
    let reply: serde_json::Value = String::from_utf8_lossy(&fork.stdout)
        .lines()
        .rev()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(|line| serde_json::from_str(line).expect("fork --json must end with one summary"))
        .expect("fork --json emitted no summary");
    let fork_project = lab.project.join(".forks/feat-plain");
    assert_eq!(
        Path::new(
            reply["project"]
                .as_str()
                .expect("fork summary must report its project")
        ),
        fork_project,
        "{reply}"
    );
    assert!(
        fork_project.is_dir(),
        "a plain checkout must be copied into `.forks`: {reply}"
    );
    assert!(
        !is_subvolume_path(&fork_project).unwrap_or(true),
        "a plain checkout copy is never a subvolume"
    );
    assert!(
        fork_project.join("Forkfile").is_file(),
        "the copy must carry the Forkfile"
    );
    assert_eq!(
        fs::read_to_string(fork_project.join("marker.txt")).expect("read the copied marker"),
        "plain checkout\n",
        "the copy must carry the parent's bytes"
    );
    assert_eq!(
        fs::metadata(fork_project.join("run.sh"))
            .expect("stat the copied run.sh")
            .permissions()
            .mode()
            & 0o777,
        0o755,
        "the copy must preserve executable modes"
    );

    let project_after = fs::metadata(&lab.project).expect("restat the plain checkout");
    assert_eq!(
        (project_after.ino(), project_after.dev()),
        (project_before.ino(), project_before.dev()),
        "fork must never replace the parent checkout"
    );
    let marker_after = fs::metadata(lab.project.join("marker.txt")).expect("restat marker.txt");
    assert_eq!(
        (marker_after.ino(), marker_after.dev()),
        (marker_before.ino(), marker_before.dev()),
        "fork must never rewrite `marker.txt`"
    );
    let forkfile_after = fs::metadata(lab.project.join("Forkfile")).expect("restat Forkfile");
    assert_eq!(
        (forkfile_after.ino(), forkfile_after.dev()),
        (forkfile_before.ino(), forkfile_before.dev()),
        "fork must never rewrite `Forkfile`"
    );
    assert_eq!(
        fs::read_to_string(lab.project.join("marker.txt")).expect("reread marker.txt"),
        "plain checkout\n"
    );
    let siblings: Vec<String> = fs::read_dir(lab.project.parent().expect("scratch root"))
        .expect("read the scratch root")
        .map(|entry| {
            entry
                .expect("read a scratch entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    assert!(
        !siblings.iter().any(|name| name.contains(".slipfork-adopt")),
        "fork must never adopt a sibling: {siblings:?}"
    );

    let drop = lab.run(&["drop", "feat-plain", "-f"]);
    assert!(
        drop.status.success(),
        "drop the plain-copied fork: {}",
        String::from_utf8_lossy(&drop.stderr)
    );
    assert!(
        !fork_project.exists(),
        "teardown must remove the copied checkout directory"
    );
    lab.daemons.0.assert_none_left();
}
