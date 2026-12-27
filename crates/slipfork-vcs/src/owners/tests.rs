//! Pure parser and matcher tests: the `specs/03` §7.7 pattern table, GitHub's last-match-wins order,
//! and the lines that are skipped. Only the file-location test touches disk, in a real `/var/tmp`
//! directory.

use std::fs;

use super::{CodeOwners, OwnerPattern, is_identity, normalize_identity};

/// Every row of the `specs/03` §7.7 pattern table, each as one owned line.
#[test]
fn the_spec_pattern_table_matches_as_written() {
    let table: &[(&str, &str, bool)] = &[
        ("*", "a", true),
        ("*", "src/a.js", true),
        ("*.js", "a.js", true),
        ("*.js", "src/a.js", true),
        ("*.js", "a.jsx", false),
        ("/docs/", "docs/a", true),
        ("/docs/", "src/docs/a", false),
        ("apps/", "apps/x", true),
        ("apps/", "src/apps/x", true),
        ("apps/", "apps", false),
        ("docs/*", "docs/a.md", true),
        ("docs/*", "docs/build/a.md", false),
        ("**/logs", "logs/x", true),
        ("**/logs", "a/logs/x", true),
        ("**/logs", "logs.txt", false),
        ("/apps/github", "apps/github", true),
        ("/apps/github", "apps/github/x", true),
        ("/apps/github", "x/apps/github", false),
    ];
    for (pattern, path, expected) in table {
        let file = CodeOwners::parse(".github/CODEOWNERS", &format!("{pattern} @owner\n"));
        assert_eq!(
            !file.owners_of(path).is_empty(),
            *expected,
            "`{pattern}` against `{path}`"
        );
    }
}

/// The forms GitHub skips do not parse, and a plain pattern does.
#[test]
fn a_pattern_github_skips_does_not_parse() {
    for text in ["!/keep", "[ab]*", "/x/[ab]", "a\\#b", "/", "!"] {
        assert!(
            OwnerPattern::parse(text).is_none(),
            "`{text}` must be skipped"
        );
    }
    assert!(OwnerPattern::parse("*.js").is_some());
}

/// The last matching line wins, and a line with no owner frees the path it names.
#[test]
fn the_last_matching_line_wins_and_a_line_with_no_owner_frees_its_path() {
    let file = CodeOwners::parse(
        ".github/CODEOWNERS",
        "* @all\n/src/ @team-src\n/src/generated/\n",
    );
    assert_eq!(
        file.owners_of("src/a.rs").to_vec(),
        vec!["@team-src".to_owned()]
    );
    assert!(file.owners_of("src/generated/x.rs").is_empty());
    assert_eq!(
        file.owners_of("README.md").to_vec(),
        vec!["@all".to_owned()]
    );
}

/// `#` starts a comment anywhere on a line; blank and comment-only lines are not rules.
#[test]
fn comments_and_blank_lines_are_ignored_wherever_the_hash_sits() {
    let file = CodeOwners::parse(
        ".github/CODEOWNERS",
        "# header\n\n   \n/docs/ @docs # the docs team\n/a/b @x#tail\n",
    );
    assert_eq!(file.owners_of("docs/x").to_vec(), vec!["@docs".to_owned()]);
    assert_eq!(file.owners_of("a/b").to_vec(), vec!["@x".to_owned()]);
    assert!(file.skipped().is_empty());
}

/// An invalid line is skipped, its number is reported, and the rule above it still applies.
#[test]
fn an_invalid_line_is_skipped_and_its_number_is_reported() {
    let text = "*  @all\n!/keep @team\n/a\\#b @team\n/x/[ab] @team\n/ok @team\n/bad notanowner\n";
    let file = CodeOwners::parse(".github/CODEOWNERS", text);
    assert_eq!(file.skipped(), &[2, 3, 4, 6]);
    assert_eq!(file.owners_of("ok").to_vec(), vec!["@team".to_owned()]);
    assert_eq!(file.owners_of("keep").to_vec(), vec!["@all".to_owned()]);
}

/// Identities are written as `CODEOWNERS` writes them and compare without regard to case.
#[test]
fn identities_are_written_as_codeowners_writes_them_and_compare_without_case() {
    assert_eq!(normalize_identity("@XOWAP").as_deref(), Some("@xowap"));
    assert_eq!(
        normalize_identity("@Acme/Platform").as_deref(),
        Some("@acme/platform")
    );
    assert_eq!(
        normalize_identity("Dev@Example.com").as_deref(),
        Some("dev@example.com")
    );
    for raw in ["", "@", "xowap", "@a/b/c", "@/x", "a b", "a@b@c", "@a b"] {
        assert!(
            normalize_identity(raw).is_none(),
            "`{raw}` is not an identity"
        );
        assert!(!is_identity(raw));
    }
    let file = CodeOwners::parse(".github/CODEOWNERS", "* @Acme/Platform\n");
    assert!(file.names("@acme/platform"));
    assert!(!file.names("@xowap"));
}

/// GitHub reads the first file it finds: `.github/` before the root, the root before `docs/`.
#[test]
fn github_reads_the_first_codeowners_file_it_finds() {
    let root = tempfile::Builder::new()
        .tempdir_in("/var/tmp")
        .expect("a disk lab directory");
    assert!(CodeOwners::read(root.path()).expect("read").is_none());

    fs::create_dir_all(root.path().join("docs")).expect("docs dir");
    fs::write(root.path().join("docs/CODEOWNERS"), "* @docs\n").expect("docs file");
    let found = CodeOwners::read(root.path())
        .expect("read")
        .expect("the docs file is found");
    assert_eq!(found.path(), "docs/CODEOWNERS");

    fs::write(root.path().join("CODEOWNERS"), "* @root\n").expect("root file");
    let found = CodeOwners::read(root.path())
        .expect("read")
        .expect("the root file is found");
    assert_eq!(found.path(), "CODEOWNERS");

    fs::create_dir_all(root.path().join(".github")).expect("github dir");
    fs::write(root.path().join(".github/CODEOWNERS"), "* @github\n").expect("github file");
    let found = CodeOwners::read(root.path())
        .expect("read")
        .expect("the .github file is found");
    assert_eq!(found.path(), ".github/CODEOWNERS");
    assert_eq!(found.text(), "* @github\n");
}
