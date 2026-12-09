//! A user's prompt row is data: every lifecycle verb must leave every prompt cell untouched.

use super::*;

/// A user's shell prompt is data: every lifecycle verb must leave every prompt cell untouched.
pub(super) const PROMPT: &str = "slipfork@slipfork-dev-vm:~/demo$ slipfork up";
/// The same line after Enter: the cursor starts on the row below the prompt, as in a real shell.
pub(super) const SEED: &str = "slipfork@slipfork-dev-vm:~/demo$ slipfork up\r\n";

pub(super) fn assert_prompt(run: &PtyRun, args: &[&str], seed_row: usize) {
    let row = run.screen.find_row(PROMPT).unwrap_or_else(|| {
        panic!(
            "`slipfork {args:?}` lost the seeded prompt\nscreen:\n{}\nbytes: {:?}",
            run.screen.text(),
            run.output
        )
    });
    assert_eq!(
        run.screen.row_text(row),
        PROMPT,
        "`slipfork {args:?}` mutated the prompt cells\nscreen:\n{}",
        run.screen.text()
    );
    if seed_row == 2 {
        assert_eq!(
            row,
            2,
            "a prompt above the flow cursor must not move\nscreen:\n{}",
            run.screen.text()
        );
    }
    // The append-only narrative never owns a scroll region or parks the cursor: assert zero cursor
    // addressing over the whole capture and that the flow cursor stays below the untouched prompt.
    // This one-for-one replaces the removed `DECSTBM`/`ESC[r`/row-40 park check: a (1,1) full-grid
    // regression cannot survive either the no-address invariant or the "below the prompt" check.
    assert_append_only(
        &run.output,
        &format!("`slipfork {}` (seeded prompt)", args[0]),
    );
    let (cursor_row, _) = run.screen.cursor();
    let cursor_line = cursor_row + 1; // 1-based, as a user reads it
    let prompt_line = row + 1;
    assert_ne!(
        cursor_line,
        1,
        "`slipfork {args:?}` (seed row {seed_row}) parked on the (1,1) top row\nscreen:\n{}",
        run.screen.text()
    );
    assert!(
        cursor_line > prompt_line,
        "`slipfork {args:?}` (seed row {seed_row}) left the flow cursor on 1-based row \
         {cursor_line}, not below the prompt on row {prompt_line}\nscreen:\n{}",
        run.screen.text()
    );
}
pub(super) fn body() {
    let mut scratch = super::live_lab::RunRoot::create_at(test_root(), "status");
    let root = scratch.to_path_buf();
    let store_root = mount_store_for(&root);
    let env = LabEnv::isolated(&mut scratch);
    let suffix = unique_suffix();
    let project_name = format!("prompt-{suffix}");
    let world_id = project_name.clone();
    let project = root.join(&project_name);
    prepare(&project, &store_root, &world_id, SUITE_FORKFILE);
    let mut guard = WorldGuard {
        run: scratch,
        project: project.clone(),
        env: env.clone(),
        store_root,
        world: world_id.clone(),
        keep: false,
    };

    // One daemon, one boot, four verbs: the prompt is seeded on the bottom row and on row 3.
    for (args, seed_row) in [
        (&["up"][..], 39usize),
        (&["restart"][..], 2usize),
        (&["up"][..], 39),
        // No fork name: this project is not a git checkout, so `fork` fails after its pane is
        // live — still real fork bytes, and no half-fork to reap.
        (&["fork"][..], 2),
        (&["down"][..], 39),
    ] {
        let run = run_pty_seeded(&project, &env, args, &[], None, Some((seed_row, SEED)));
        if !run.status.success() && args[0] != "fork" {
            guard.keep = true;
            panic!(
                "PTY `slipfork {args:?}` failed\nscreen:\n{}\nbytes: {:?}",
                run.screen.text(),
                run.output
            );
        }
        assert_prompt(&run, args, seed_row);
    }
    drop(guard);
}
