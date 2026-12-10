use super::*;

#[test]
fn table_matches_the_declared_at_tools_and_installs() {
    let names: Vec<&str> = PREQUEL_TOOLS.iter().map(|tool| tool.name).collect();
    assert_eq!(
        names,
        [
            "uv", "poetry", "pnpm", "npm", "yarn", "bun", "composer", "bundle", "go", "cargo"
        ]
    );
    assert_eq!(
        PrequelTool::lookup("uv").map(|tool| tool.install),
        Some("uv sync")
    );
    assert_eq!(
        PrequelTool::lookup("go").map(|tool| tool.install),
        Some("go mod download")
    );
    assert_eq!(
        PrequelTool::lookup("cargo").map(|tool| tool.lockfile),
        Some("Cargo.lock")
    );
    assert_eq!(
        PrequelTool::lookup("uv").and_then(|tool| tool.exec),
        Some(ToolExec {
            subcommand: "run",
            bin_dir: "/opt/slipfork/venv/bin",
        })
    );
    // The literal pairs a `uv` pod must carry: spelled out, never compared to the constant itself.
    assert_eq!(
        PrequelTool::lookup("uv").map(|tool| tool.pod_env),
        Some(
            &[
                ("UV_PYTHON_DOWNLOADS", "never"),
                ("UV_PYTHON_PREFERENCE", "only-system"),
                ("UV_PROJECT_ENVIRONMENT", "/opt/slipfork/venv"),
            ][..]
        )
    );
    assert!(PrequelTool::lookup("pnpm").is_some_and(|tool| tool.pod_env.is_empty()));
    assert_eq!(
        PrequelTool::lookup("yarn").and_then(|tool| tool.exec),
        Some(ToolExec {
            subcommand: "exec",
            bin_dir: "node_modules/.bin",
        })
    );
    assert!(PrequelTool::lookup("bun").is_some_and(|tool| tool.exec.is_none()));
    assert!(PrequelTool::lookup("python").is_none());
}

/// `bun.lock` wins over `bun.lockb` within one folder, the nearest folder holding either wins over a
/// farther one, and a project with neither has no workspace root.
#[test]
fn bun_finds_its_text_or_binary_lockfile_in_the_nearest_folder() {
    use std::fs;
    use std::path::{Path, PathBuf};

    let dir = tempfile::Builder::new()
        .prefix("slipfork-bun-lockfile-")
        .tempdir_in(crate::scratch_base())
        .expect("disk-backed root");
    let root = dir.path();
    let bun = PrequelTool::lookup("bun").expect("the bun row");
    let app = Path::new("front/app");
    fs::create_dir_all(root.join(app)).expect("the image folder");
    assert_eq!(
        bun.find_workspace(root, app),
        None,
        "no lockfile, no workspace"
    );

    fs::write(root.join("bun.lockb"), b"binary").expect("a root binary lockfile");
    assert_eq!(
        bun.find_workspace(root, app),
        Some((PathBuf::from("."), PathBuf::from("bun.lockb")))
    );

    fs::create_dir_all(root.join("front")).expect("the nearer folder");
    fs::write(root.join("front/bun.lockb"), b"binary").expect("a nearer binary lockfile");
    fs::write(root.join("front/bun.lock"), b"{}").expect("a nearer text lockfile");
    assert_eq!(
        bun.find_workspace(root, app),
        Some((PathBuf::from("front"), PathBuf::from("front/bun.lock"))),
        "the nearest folder wins, and within it the text lockfile is read first"
    );

    fs::remove_file(root.join("front/bun.lock")).expect("drop the text lockfile");
    assert_eq!(
        bun.find_workspace(root, app),
        Some((PathBuf::from("front"), PathBuf::from("front/bun.lockb"))),
        "with only the binary lockfile nearby, it is the workspace root"
    );
}

/// Only uv's own interpreter-mismatch errors become the one-line cause; every other failure keeps
/// its raw exit line.
#[test]
fn interpreter_mismatch_names_the_one_line_cause() {
    let lines = |text: &str| -> Vec<String> { text.lines().map(str::to_owned).collect() };
    assert_eq!(
        uv_interpreter_mismatch(&lines(
            "Using CPython 3.13.5 interpreter at: /usr/bin/python3.13\nerror: The requested interpreter resolved to Python 3.13.5, which is incompatible with the project's Python requirement: `>=3.14` (from `project.requires-python`)\n"
        ))
        .as_deref(),
        Some(
            "The requested interpreter resolved to Python 3.13.5, which is incompatible with the project's Python requirement: `>=3.14` (from `project.requires-python`)"
        )
    );
    assert_eq!(
        uv_interpreter_mismatch(&lines(
            "error: No interpreter found for Python >=3.14 in search path\n"
        ))
        .as_deref(),
        Some("No interpreter found for Python >=3.14 in search path")
    );
    assert_eq!(
        uv_interpreter_mismatch(&lines("error: network unreachable\n")),
        None
    );
    // The real pod transcript: `CLICOLOR_FORCE=1` makes uv colour its `error:` label.
    assert_eq!(
        uv_interpreter_mismatch(&lines(
            "\u{1b}[1m\u{1b}[31merror\u{1b}[39m\u{1b}[0m: No interpreter found for Python 3.14 in search path\n"
        ))
        .as_deref(),
        Some("No interpreter found for Python 3.14 in search path")
    );
}

#[test]
fn direct_bin_is_the_only_tokenizer_for_the_documented_grammar() {
    let uv = direct_bin("@uv run uvicorn app.main:app --reload").expect("uv run resolves");
    assert_eq!(uv.tool.name, "uv");
    assert_eq!(uv.bin, "uvicorn");
    assert_eq!(uv.rest, " app.main:app --reload");
    assert_eq!(uv.program("/project"), "/opt/slipfork/venv/bin/uvicorn");
    assert_eq!(uv.bin_dir("/project/front"), "/opt/slipfork/venv/bin");

    let pnpm = direct_bin("@pnpm exec vite dev").expect("pnpm exec resolves");
    assert_eq!(pnpm.bin, "vite");
    assert_eq!(pnpm.rest, " dev");
    assert_eq!(
        pnpm.program("/project/front"),
        "/project/front/node_modules/.bin/vite"
    );

    assert_eq!(
        direct_bin("@npm exec esbuild --bundle"),
        Some(DirectBin {
            tool: PrequelTool::lookup("npm").expect("npm row"),
            exec: ToolExec {
                subcommand: "exec",
                bin_dir: "node_modules/.bin"
            },
            bin: "esbuild",
            rest: " --bundle",
        })
    );

    assert!(
        direct_bin("@bun exec vite").is_none(),
        "bun has no documented exec"
    );
    assert!(direct_bin("@poetry run pytest").is_none());
    assert!(
        direct_bin("@uv run -m uvicorn").is_none(),
        "flag-first never resolves"
    );
    assert!(direct_bin("@uv sync").is_none());
    assert!(direct_bin("uv run uvicorn").is_none());
    assert!(direct_bin("@uv").is_none());
}

#[test]
fn stamps_are_pure_and_track_every_byte() {
    let lock = PathBuf::from("uv.lock");
    let first = stamp_of(&[(lock.clone(), Some(b"version = 1\n".to_vec()))]);
    let again = stamp_of(&[(lock.clone(), Some(b"version = 1\n".to_vec()))]);
    assert_eq!(first, again);
    let changed = stamp_of(&[(lock.clone(), Some(b"version = 2\n".to_vec()))]);
    assert_ne!(first, changed);
    let other = stamp_of(&[(PathBuf::from("other.lock"), Some(b"version = 1\n".to_vec()))]);
    assert_ne!(first, other);
    assert_ne!(
        stamp_of(&[(lock, None)]),
        stamp_of(&[(PathBuf::from("uv.lock"), Some(Vec::new()))])
    );
}

/// `uv sync` reads `pyproject.toml`, so an edit to that manifest alone stales the install stamp,
/// while the same workspace with only `uv.lock` stays current (a missing manifest hashes as absent).
#[test]
fn a_pyproject_edit_stales_the_uv_install_stamp() {
    let root =
        crate::scratch_base().join(format!("slipfork-stamp-manifest-{}", std::process::id()));
    std::fs::create_dir_all(&root).expect("disk-backed workspace");
    std::fs::write(root.join("uv.lock"), "version = 1\n").expect("write uv.lock");
    let doc = crate::parse(
        "# forkfile: 0.1\n\nimage app . {\n  service web {\n    run: @uv run app\n  }\n}\n",
    )
    .expect("the uv service parses");
    let node = boot_plan(&doc, &root).nodes[0].clone();
    assert!(
        node.is_current(&root),
        "a lockfile-only workspace is current"
    );

    std::fs::write(
        root.join("pyproject.toml"),
        "[project]\nname = \"app\"\ndependencies = [\"six\"]\n",
    )
    .expect("write pyproject.toml");
    let stale = !node.is_current(&root);
    let _ = std::fs::remove_dir_all(&root);
    assert!(
        stale,
        "a pyproject-only edit must stale the install that the head already counts"
    );
}

/// A `@bun` project with no lockfile compiles, and its first install is planned on `bun.lock` in the
/// image folder: the same first-install path every other manager takes, so the install writes it.
#[test]
fn a_bun_project_with_no_lockfile_plans_its_install_on_bun_lock() {
    let dir = tempfile::Builder::new()
        .prefix("slipfork-bun-first-install-")
        .tempdir_in(crate::scratch_base())
        .expect("disk-backed root");
    let root = dir.path();
    std::fs::create_dir_all(root.join("app")).expect("the image folder");
    let source = "# forkfile: 0.1\n\nimage app ./app {\n    service app-web {\n        port 8000\n        pre-deploy: @bun install\n        run: node server.js\n    }\n}\n";
    let checked = crate::compile_in(source, root).expect("a bun project with no lockfile compiles");
    let plan = boot_plan(&checked.document, root);
    let install = plan
        .nodes
        .iter()
        .find(|node| node.tool.as_deref() == Some("bun"))
        .expect("the bun install is planned");
    assert_eq!(install.command, "bun install");
    assert_eq!(install.directory, PathBuf::from("app"));
    assert_eq!(install.patterns, vec![PathBuf::from("app/bun.lock")]);
}
