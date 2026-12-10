use std::fs;
use std::path::PathBuf;

use tempfile::TempDir;

use super::*;

const PKG: &str = r#"{"name":"pkg"}"#;

/// A disk project with each `(path, text)` written, parents included. Unix keeps it under `/var/tmp`,
/// off the RAM-backed `/tmp`; Windows has no `/var/tmp`, so it takes the platform temp directory.
fn project(files: &[(&str, &str)]) -> TempDir {
    let base = if cfg!(unix) {
        PathBuf::from("/var/tmp")
    } else {
        std::env::temp_dir()
    };
    let root = tempfile::Builder::new()
        .prefix("node-workspace-")
        .tempdir_in(base)
        .expect("disk-backed project root");
    for (path, text) in files {
        let file = root.path().join(path);
        fs::create_dir_all(file.parent().expect("a parent directory")).expect("create parents");
        fs::write(&file, text).expect("write a fixture");
    }
    root
}

/// A `pnpm-workspace.yaml` listing `patterns` under `packages:`.
fn pnpm(patterns: &[&str]) -> String {
    let entries: String = patterns
        .iter()
        .map(|pattern| format!("  - '{pattern}'\n"))
        .collect();
    format!("packages:\n{entries}")
}

fn outcome(root: &TempDir, lockdir: &str) -> Result<Vec<String>, String> {
    NodeWorkspace::resolve(root.path(), lockdir).map(|workspace| workspace.packages().to_vec())
}

fn resolved(files: &[(&str, &str)], lockdir: &str) -> Result<Vec<String>, String> {
    outcome(&project(files), lockdir)
}

/// The refusal, which must be exactly one cause line followed by one `next:` remedy line.
fn refusal_of(result: Result<Vec<String>, String>) -> String {
    let error = result.expect_err("the workspace must fail closed");
    let (cause, next) = error
        .split_once("\nnext: ")
        .unwrap_or_else(|| panic!("a `next:` remedy: {error}"));
    assert!(
        !cause.contains('\n') && !next.contains('\n') && !next.is_empty(),
        "one cause line and one remedy line: {error}"
    );
    error
}

#[test]
fn a_pnpm_workspace_expands_its_packages_once_and_skips_bare_directories() {
    let packages = resolved(
        &[
            (
                "pnpm-workspace.yaml",
                &pnpm(&["packages/*", "./packages/a/"]),
            ),
            ("packages/a/package.json", PKG),
            ("packages/b/package.json", PKG),
            ("packages/bare/readme.md", "no manifest"),
        ],
        ".",
    );
    assert_eq!(packages, Ok(vec!["packages/a".into(), "packages/b".into()]));
}

#[test]
fn package_json_workspaces_expand_as_an_array_or_an_object() {
    let array = resolved(
        &[
            ("package.json", r#"{"name":"root","workspaces":["apps/*"]}"#),
            ("apps/web/package.json", PKG),
        ],
        ".",
    );
    assert_eq!(array, Ok(vec!["apps/web".into()]));
    let object = resolved(
        &[
            ("package.json", r#"{"workspaces":{"packages":["libs/*"]}}"#),
            ("libs/core/package.json", PKG),
        ],
        ".",
    );
    assert_eq!(object, Ok(vec!["libs/core".into()]));
}

#[test]
fn a_lockdir_scopes_its_packages_to_its_own_directory() {
    let files = [
        ("front/pnpm-workspace.yaml", pnpm(&["packages/*"])),
        ("front/packages/a/package.json", PKG.to_owned()),
        ("packages/x/package.json", PKG.to_owned()),
    ];
    let files: Vec<(&str, &str)> = files.iter().map(|(p, t)| (*p, t.as_str())).collect();
    let root = project(&files);
    assert_eq!(outcome(&root, "front"), Ok(vec!["front/packages/a".into()]));
    assert_eq!(
        outcome(&root, "front/"),
        Ok(vec!["front/packages/a".into()]),
        "a trailing slash names the same lockfile directory"
    );
}

#[test]
fn star_question_and_double_star_expand_as_a_shell_glob_would() {
    let tree = [
        ("packages/a/package.json", PKG),
        ("packages/ab/package.json", PKG),
        ("apps/x/package.json", PKG),
        ("apps/x/y/package.json", PKG),
    ];
    let single = pnpm(&["packages/?"]);
    let question = project(&[tree[0], tree[1], ("pnpm-workspace.yaml", single.as_str())]);
    assert_eq!(
        outcome(&question, "."),
        Ok(vec!["packages/a".into()]),
        "`?` is one character"
    );
    let star = pnpm(&["packages/*"]);
    let wild = project(&[tree[0], tree[1], ("pnpm-workspace.yaml", star.as_str())]);
    assert_eq!(
        outcome(&wild, "."),
        Ok(vec!["packages/a".into(), "packages/ab".into()])
    );
    let deep = pnpm(&["apps/**"]);
    let double = project(&[tree[2], tree[3], ("pnpm-workspace.yaml", deep.as_str())]);
    assert_eq!(
        outcome(&double, "."),
        Ok(vec!["apps/x".into(), "apps/x/y".into()]),
        "`**` descends any depth of real directories"
    );
}

#[test]
fn exclusions_remove_packages_and_double_star_never_descends_node_modules_or_dot_dirs() {
    let patterns = pnpm(&["packages/*", "!packages/legacy", "apps/**"]);
    let packages = resolved(
        &[
            ("pnpm-workspace.yaml", &patterns),
            ("packages/a/package.json", PKG),
            ("packages/legacy/package.json", PKG),
            ("apps/web/package.json", PKG),
            ("apps/web/node_modules/dep/package.json", PKG),
            ("apps/web/.cache/x/package.json", PKG),
            ("apps/.hidden/pkg/package.json", PKG),
        ],
        ".",
    );
    assert_eq!(packages, Ok(vec!["apps/web".into(), "packages/a".into()]));
}

#[test]
fn a_settings_only_or_unparsable_workspace_file_is_a_plain_project() {
    assert_eq!(
        resolved(
            &[
                ("pnpm-workspace.yaml", "allowBuilds:\n  esbuild: true\n"),
                ("package.json", r#"{"name":"front"}"#),
            ],
            "."
        ),
        Ok(Vec::new())
    );
    assert_eq!(
        resolved(
            &[
                ("pnpm-workspace.yaml", "packages: [\n"),
                ("package.json", "not json"),
            ],
            "."
        ),
        Ok(Vec::new()),
        "a file that does not parse is left to the pod's own install"
    );
    assert_eq!(
        resolved(&[("apps/readme", "x")], "apps"),
        Ok(Vec::new()),
        "a lockfile directory with no manifest is plain"
    );
    assert_eq!(
        resolved(
            &[("package.json", r#"{"workspaces":{"nohoist":["x/*"]}}"#)],
            "."
        ),
        Ok(Vec::new()),
        "an object without a `packages` list declares no workspace"
    );
    assert_eq!(
        resolved(&[("pnpm-workspace.yaml", "packages: []\n")], "."),
        Ok(Vec::new()),
        "an empty `packages` list declares no workspace"
    );
}

#[test]
fn a_pattern_that_matches_no_package_directory_is_refused_by_name() {
    let no_package = pnpm(&["packages/*"]);
    let error = refusal_of(resolved(
        &[
            ("pnpm-workspace.yaml", &no_package),
            ("packages/readme.md", "x"),
        ],
        ".",
    ));
    assert!(
        error.contains("`packages/*` in `pnpm-workspace.yaml` matches no package directory"),
        "{error}"
    );
    let root_only = pnpm(&["."]);
    let error = refusal_of(resolved(
        &[("pnpm-workspace.yaml", &root_only), ("package.json", PKG)],
        ".",
    ));
    assert!(error.contains("`.` in `pnpm-workspace.yaml`"), "{error}");
}

#[test]
fn excluding_every_package_leaves_no_workspace_and_is_refused() {
    let patterns = pnpm(&["packages/*", "!packages/**"]);
    let error = refusal_of(resolved(
        &[
            ("pnpm-workspace.yaml", &patterns),
            ("packages/a/package.json", PKG),
        ],
        ".",
    ));
    assert!(
        error.contains("every package in `pnpm-workspace.yaml` is excluded"),
        "{error}"
    );
    let only_exclusions = pnpm(&["!packages/a"]);
    let error = refusal_of(resolved(
        &[
            ("pnpm-workspace.yaml", &only_exclusions),
            ("packages/a/package.json", PKG),
        ],
        ".",
    ));
    assert!(
        error.contains(
            "`pnpm-workspace.yaml` lists only exclusions, so `.` has no workspace package"
        ),
        "{error}"
    );
}

#[test]
fn a_pattern_that_leaves_the_lockdir_is_refused() {
    let absolute = pnpm(&["/etc/*"]);
    let error = refusal_of(resolved(&[("pnpm-workspace.yaml", &absolute)], "."));
    assert!(
        error.contains("`/etc/*` in `pnpm-workspace.yaml` is an absolute path"),
        "{error}"
    );
    let climbing = pnpm(&["../sibling/*"]);
    let error = refusal_of(resolved(&[("pnpm-workspace.yaml", &climbing)], "."));
    assert!(
        error.contains("`../sibling/*` in `pnpm-workspace.yaml` climbs out of `.`"),
        "{error}"
    );
    let inside_front = pnpm(&["../x/*"]);
    let error = refusal_of(resolved(
        &[("front/pnpm-workspace.yaml", &inside_front)],
        "front",
    ));
    assert!(
        error.contains("climbs out of `front`") && error.contains("front/pnpm-workspace.yaml"),
        "{error}"
    );
}

/// Symlinks need `std::os::unix`: the Windows build compiles this file, so the test is Unix-only.
#[test]
#[cfg(unix)]
fn a_symlinked_package_is_refused_and_never_followed() {
    let patterns = pnpm(&["packages/*"]);
    let root = project(&[
        ("pnpm-workspace.yaml", &patterns),
        ("packages/real/package.json", PKG),
        ("elsewhere/package.json", PKG),
    ]);
    std::os::unix::fs::symlink(
        root.path().join("elsewhere"),
        root.path().join("packages/link"),
    )
    .expect("a symlinked package");
    let error = refusal_of(outcome(&root, "."));
    assert!(
        error.contains("`packages/link`") && error.contains("a symlink"),
        "{error}"
    );
    let literal = pnpm(&["packages/link"]);
    let root = project(&[
        ("pnpm-workspace.yaml", &literal),
        ("elsewhere/package.json", PKG),
    ]);
    std::fs::create_dir_all(root.path().join("packages")).expect("packages/");
    std::os::unix::fs::symlink(
        root.path().join("elsewhere"),
        root.path().join("packages/link"),
    )
    .expect("a literal symlinked package");
    let error = refusal_of(outcome(&root, "."));
    assert!(error.contains("`packages/link`"), "{error}");

    let deep = pnpm(&["packages/**"]);
    let root = project(&[
        ("pnpm-workspace.yaml", &deep),
        ("packages/real/package.json", PKG),
        ("elsewhere/package.json", PKG),
    ]);
    std::os::unix::fs::symlink(
        root.path().join("elsewhere"),
        root.path().join("packages/link"),
    )
    .expect("a symlinked package under `**`");
    let error = refusal_of(outcome(&root, "."));
    assert!(
        error.contains("`packages/link`") && error.contains("a symlink"),
        "`**` must refuse a symlinked directory too, whatever follows it: {error}"
    );
}

#[test]
#[cfg(unix)]
fn a_symlinked_manifest_is_refused_and_never_read() {
    let patterns = pnpm(&["packages/*"]);
    let root = project(&[
        ("pnpm-workspace.yaml", &patterns),
        ("packages/b/package.json", PKG),
        ("elsewhere/package.json", PKG),
    ]);
    fs::create_dir_all(root.path().join("packages/a")).expect("packages/a");
    std::os::unix::fs::symlink(
        root.path().join("elsewhere/package.json"),
        root.path().join("packages/a/package.json"),
    )
    .expect("a symlinked package manifest");
    let error = refusal_of(outcome(&root, "."));
    assert!(
        error.contains("`packages/a/package.json` is a symlink")
            && error.contains("`packages/*` in `pnpm-workspace.yaml`"),
        "{error}"
    );

    let nested = project(&[
        ("pnpm-workspace.yaml", &patterns),
        ("packages/a/package.json", PKG),
        ("elsewhere/pnpm-workspace.yaml", "packages: []\n"),
    ]);
    std::os::unix::fs::symlink(
        nested.path().join("elsewhere/pnpm-workspace.yaml"),
        nested.path().join("packages/a/pnpm-workspace.yaml"),
    )
    .expect("a symlinked nested workspace file");
    let error = refusal_of(outcome(&nested, "."));
    assert!(
        error.contains("`packages/a/pnpm-workspace.yaml` is a symlink"),
        "{error}"
    );

    let root_link = project(&[("elsewhere/package.json", PKG)]);
    std::os::unix::fs::symlink(
        root_link.path().join("elsewhere/package.json"),
        root_link.path().join("package.json"),
    )
    .expect("a symlinked root manifest");
    let error = refusal_of(outcome(&root_link, "."));
    assert!(error.contains("`package.json` is a symlink"), "{error}");
}

/// A manifest that is a directory (`EISDIR`) is an unreadable manifest: the refusal names the file and
/// the pattern that reached it, and its remedy line.
#[test]
fn a_manifest_that_is_a_directory_is_refused_with_its_remedy() {
    let patterns = pnpm(&["packages/*"]);
    let root = project(&[
        ("pnpm-workspace.yaml", &patterns),
        ("packages/b/package.json", PKG),
    ]);
    fs::create_dir_all(root.path().join("packages/a/package.json"))
        .expect("a directory named package.json");
    let error = refusal_of(outcome(&root, "."));
    assert!(
        error.contains(
            "read `packages/a/package.json` while expanding `packages/*` in `pnpm-workspace.yaml`"
        ),
        "{error}"
    );
    let root_dir = project(&[("package.json/readme", "x")]);
    let error = refusal_of(outcome(&root_dir, "."));
    assert!(error.contains("read `package.json`: "), "{error}");
}

#[test]
fn a_package_that_declares_its_own_workspace_is_refused_by_that_file() {
    let patterns = pnpm(&["packages/*"]);
    let nested_pnpm = refusal_of(resolved(
        &[
            ("pnpm-workspace.yaml", &patterns),
            ("packages/a/package.json", PKG),
            ("packages/a/pnpm-workspace.yaml", &pnpm(&["x/*"])),
        ],
        ".",
    ));
    assert!(
        nested_pnpm.contains("packages/a/pnpm-workspace.yaml")
            && nested_pnpm.contains("cannot nest"),
        "{nested_pnpm}"
    );
    let nested_json = refusal_of(resolved(
        &[
            ("pnpm-workspace.yaml", &patterns),
            (
                "packages/b/package.json",
                r#"{"name":"b","workspaces":["y/*"]}"#,
            ),
        ],
        ".",
    ));
    assert!(
        nested_json.contains("packages/b/package.json"),
        "{nested_json}"
    );
}

#[test]
fn glob_syntax_this_owner_does_not_expand_is_refused_never_guessed() {
    for pattern in [
        "packages/{a,b}",
        "packages/[ab]",
        "packages/(x)",
        "packages\\x",
        "a!b",
        "packages/**x",
        "!!packages/a",
    ] {
        let patterns = pnpm(&[pattern]);
        let error = refusal_of(resolved(
            &[
                ("pnpm-workspace.yaml", &patterns),
                ("packages/a/package.json", PKG),
            ],
            ".",
        ));
        assert!(
            error.contains("uses glob syntax this workspace does not expand"),
            "`{pattern}`: {error}"
        );
    }
}

#[test]
fn a_non_string_workspace_entry_is_refused_by_its_file() {
    let pnpm_error = refusal_of(resolved(
        &[(
            "pnpm-workspace.yaml",
            "packages:\n  - 'packages/*'\n  - 7\n",
        )],
        ".",
    ));
    assert!(
        pnpm_error.contains("`pnpm-workspace.yaml` lists a workspace entry that is not a string"),
        "{pnpm_error}"
    );
    let json_error = refusal_of(resolved(
        &[("package.json", r#"{"workspaces":["packages/*",3]}"#)],
        ".",
    ));
    assert!(
        json_error.contains("`package.json` lists a workspace entry that is not a string"),
        "{json_error}"
    );
}

#[test]
fn segment_matching_follows_shell_glob_rules() {
    assert!(segment_matches("*", "a"));
    assert!(segment_matches("a*", "ab"));
    assert!(segment_matches("*b*", "abc"));
    assert!(!segment_matches("*a", "ab"));
    assert!(segment_matches("a?c", "abc"));
    assert!(!segment_matches("a?c", "ac"));
    assert!(
        !segment_matches("*", ".hidden"),
        "a dot needs a dot pattern"
    );
    assert!(segment_matches(".*", ".hidden"));
}
