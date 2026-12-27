//! The plan as plain values: each rule of `specs/03` §7.7 on a hand-written file list. No disk, no
//! mount: the listing is the input, so each assertion names the rule it checks.

use slipfork_vcs::{CheckoutListing, CodeOwners};

use super::{LockPlan, MAX_SINGLE_LOCKS, PlanNotice};

fn owners(path: &str, text: &str) -> CodeOwners {
    CodeOwners::parse(path, text)
}

fn ids(identities: &[&str]) -> Vec<String> {
    identities.iter().map(|id| (*id).to_owned()).collect()
}

fn listing(files: &[&str], present: &[&str]) -> CheckoutListing {
    CheckoutListing {
        files: files.iter().map(|file| (*file).to_owned()).collect(),
        submodules: Vec::new(),
        submodule_git: Vec::new(),
        present: present.iter().map(|path| (*path).to_owned()).collect(),
        own_git: true,
    }
}

fn plan(codeowners: &CodeOwners, identities: &[&str], listing: &CheckoutListing) -> LockPlan {
    LockPlan::build(Some(codeowners), &ids(identities), listing, &[])
}

/// A `*` owned by a team the fork does not hold locks the whole checkout as one folder, and the plan
/// names that rule. Every file is read-only, the `.git` folder included.
#[test]
fn a_star_owned_by_a_team_the_fork_lacks_locks_the_whole_checkout() {
    let rules = owners(".github/CODEOWNERS", "* @acme/team\n");
    let files = listing(
        &["src/a.rs", "src/b.rs", ".github/CODEOWNERS"],
        &[".git", ".github/CODEOWNERS"],
    );
    let made = plan(&rules, &["@xowap"], &files);
    assert_eq!(made.folders, vec![String::new()]);
    assert!(made.files.is_empty(), "{made:?}");
    assert_eq!(made.read_only, 3);
    assert_eq!(
        made.notices,
        vec![
            PlanNotice::WholeProject {
                pattern: "*".to_owned(),
                owners: vec!["@acme/team".to_owned()],
                path: ".github/CODEOWNERS".to_owned(),
                line: 1,
            },
            PlanNotice::ReadOnly {
                count: 3,
                path: ".github/CODEOWNERS".to_owned(),
            },
        ]
    );
}

/// A checkout inside another repository has no `.git` of its own: nothing is reserved or locked.
#[test]
fn a_checkout_without_its_own_git_reserves_nothing() {
    let mut inside = listing(&["a.rs"], &[]);
    inside.own_git = false;
    assert_eq!(
        LockPlan::build(None, &[], &inside, &[]),
        LockPlan::default()
    );
}

/// A fork that holds the owner of every file locks nothing but `.git`.
#[test]
fn a_star_owned_by_an_identity_the_fork_holds_locks_nothing_but_git() {
    let rules = owners(".github/CODEOWNERS", "* @acme/team\n");
    let files = listing(&["src/a.rs"], &[".git", ".github/CODEOWNERS"]);
    let made = plan(&rules, &["@acme/team"], &files);
    assert_eq!(made.folders, vec![".git".to_owned()]);
    assert!(made.files.is_empty());
    assert_eq!(made.read_only, 0);
    assert!(made.notices.is_empty(), "{made:?}");
}

/// A folder is locked whole only when every file under it is locked; a file of `src/` that no line
/// owns keeps `src/` writable, and `docs/` folds.
#[test]
fn a_folder_locks_whole_only_when_every_file_in_it_is_locked() {
    let rules = owners(".github/CODEOWNERS", "/docs/ @acme/docs\n");
    let files = listing(
        &["docs/a.md", "docs/sub/b.md", "src/c.rs"],
        &[".git", "docs", ".github/CODEOWNERS"],
    );
    let made = plan(&rules, &[], &files);
    assert_eq!(made.folders, vec![".git".to_owned(), "docs".to_owned()]);
    // The rules file no line owns is locked in every fork, so it is the one single file here.
    assert_eq!(
        made.files,
        vec![".github/CODEOWNERS".to_owned()],
        "{made:?}"
    );
    assert_eq!(made.read_only, 3);
}

/// A later line that frees one file inside a folder keeps the folder from folding: that file is a
/// single lock of its own.
#[test]
fn a_free_file_inside_an_owned_folder_keeps_the_folder_from_folding() {
    let rules = owners(".github/CODEOWNERS", "/docs/ @acme/docs\n/docs/README.md\n");
    let files = listing(&["docs/a.md", "docs/README.md"], &[".git", "docs"]);
    let made = plan(&rules, &[], &files);
    assert_eq!(made.folders, vec![".git".to_owned()]);
    assert_eq!(made.files, vec!["docs/a.md".to_owned()]);
    assert_eq!(made.read_only, 1);
}

/// A wildcard over files spread across folders locks single files, and no folder folds because one
/// file in it is free.
#[test]
fn a_wildcard_locks_single_files_when_no_folder_is_wholly_owned() {
    let rules = owners(".github/CODEOWNERS", "*.ts @acme/web\n");
    let files = listing(&["src/a.ts", "src/b.js"], &[".git"]);
    let made = plan(&rules, &[], &files);
    assert_eq!(made.folders, vec![".git".to_owned()]);
    assert_eq!(made.files, vec!["src/a.ts".to_owned()]);
    assert_eq!(made.read_only, 1);
}

/// `.git` is always a folder lock, and a `.git` that is missing is reserved, created empty and then
/// locked.
#[test]
fn git_is_locked_whole_and_missing_git_is_reserved() {
    let rules = owners(".github/CODEOWNERS", "/docs/ @acme/docs\n");
    let files = listing(&["docs/a.md"], &["docs"]);
    let made = plan(&rules, &[], &files);
    assert_eq!(made.reserved_folders, vec![".git".to_owned()]);
    assert_eq!(made.folders, vec!["docs".to_owned()]);

    let present = listing(&["docs/a.md"], &["docs", ".git"]);
    let made = plan(&rules, &[], &present);
    assert!(made.reserved_folders.is_empty(), "{made:?}");
    assert_eq!(made.folders, vec![".git".to_owned(), "docs".to_owned()]);
}

/// A folder the rules own that does not exist yet is reserved; a folder the fork holds is not.
#[test]
fn a_missing_owned_folder_is_reserved_and_a_held_one_is_not() {
    let rules = owners(".github/CODEOWNERS", "/.opencode/ @acme/platform\n");
    let files = listing(&[], &[".git"]);
    let made = plan(&rules, &[], &files);
    assert_eq!(made.reserved_folders, vec![".opencode".to_owned()]);

    let held = plan(&rules, &["@acme/platform"], &files);
    assert!(held.reserved_folders.is_empty(), "{held:?}");
}

/// The `CODEOWNERS` places GitHub reads before the one in use are reserved as empty folders while
/// they are missing, and a file below a reserved place is locked.
#[test]
fn an_earlier_codeowners_place_that_is_missing_is_reserved() {
    let rules = owners("docs/CODEOWNERS", "* @acme/team\n");
    let files = listing(&["docs/CODEOWNERS"], &["docs/CODEOWNERS", ".git"]);
    let made = plan(&rules, &["@xowap"], &files);
    assert_eq!(
        made.reserved_places,
        vec![".github/CODEOWNERS".to_owned(), "CODEOWNERS".to_owned()]
    );
    assert!(made.locks(".github/CODEOWNERS/new.md"), "{made:?}");
}

/// A file at a place GitHub reads before the rules file, with no owner line, is locked like the rules
/// file: a fork's leftover empty file there stays locked, and no folder is reserved over it.
#[test]
fn an_earlier_codeowners_file_no_line_owns_is_locked_like_the_rules_file() {
    let rules = owners("CODEOWNERS", "/docs/ @acme/docs\n");
    let files = listing(
        &[".github/CODEOWNERS", "CODEOWNERS"],
        &[".git", ".github/CODEOWNERS", "CODEOWNERS"],
    );
    let made = plan(&rules, &[], &files);
    assert_eq!(
        made.files,
        vec![".github/CODEOWNERS".to_owned(), "CODEOWNERS".to_owned()],
        "{made:?}"
    );
    assert!(made.reserved_places.is_empty(), "{made:?}");
    assert!(made.locks(".github/CODEOWNERS"));
}

/// A rules file that no line gives an owner is locked in every fork, even though nothing else is.
#[test]
fn a_codeowners_file_no_line_owns_is_locked_in_every_fork() {
    let rules = owners(".github/CODEOWNERS", "# nothing owned yet\n");
    let files = listing(
        &[".github/CODEOWNERS", "a.rs"],
        &[".github/CODEOWNERS", ".git"],
    );
    let made = plan(&rules, &["@xowap"], &files);
    assert_eq!(made.files, vec![".github/CODEOWNERS".to_owned()]);
    assert_eq!(made.folders, vec![".git".to_owned()]);
    assert_eq!(made.read_only, 1);
}

/// An unchecked-out submodule is an empty folder: an owned literal path on it is locked by the fold
/// and never reserved, so the plan reserves nothing over the submodule.
#[test]
fn an_unchecked_out_submodule_is_locked_by_the_fold_and_never_reserved() {
    let rules = owners(".github/CODEOWNERS", "/vendor/lib/ @acme/platform\n");
    let mut files = listing(&[], &[".git"]);
    files.submodules.push("vendor/lib".to_owned());
    let made = plan(&rules, &[], &files);
    assert!(made.reserved_folders.is_empty(), "{made:?}");
    assert_eq!(
        made.folders,
        vec![".git".to_owned(), "vendor/lib".to_owned()]
    );
}

/// Over the limit, the wildcard line gets no single-file locks, and the notice names it with its
/// match count. The files it matched stay writable.
#[test]
fn a_wildcard_over_the_single_file_limit_gets_none_and_is_named() {
    let rules = owners(".github/CODEOWNERS", "*.log @acme/ops\n");
    let names: Vec<String> = (0..=MAX_SINGLE_LOCKS)
        .map(|i| format!("f{i}.log"))
        .collect();
    let refs: Vec<&str> = names.iter().map(String::as_str).collect();
    let files = listing(&refs, &[".git"]);
    let made = plan(&rules, &[], &files);
    assert!(made.files.is_empty(), "{made:?}");
    assert!(made.folders == vec![".git".to_owned()], "{made:?}");
    assert_eq!(made.read_only, 0);
    assert_eq!(
        made.notices,
        vec![PlanNotice::TooMany {
            pattern: "*.log".to_owned(),
            matched: MAX_SINGLE_LOCKS + 1,
        }]
    );
}

/// Exactly the limit is not over it: every file gets its lock, and nothing is reported.
#[test]
fn a_wildcard_at_the_single_file_limit_locks_every_file() {
    let rules = owners(".github/CODEOWNERS", "*.log @acme/ops\n");
    let names: Vec<String> = (0..MAX_SINGLE_LOCKS).map(|i| format!("f{i}.log")).collect();
    let refs: Vec<&str> = names.iter().map(String::as_str).collect();
    let made = plan(&rules, &[], &listing(&refs, &[".git"]));
    assert_eq!(made.files.len(), MAX_SINGLE_LOCKS);
    assert_eq!(made.read_only, MAX_SINGLE_LOCKS);
    assert_eq!(
        made.notices,
        vec![PlanNotice::ReadOnly {
            count: MAX_SINGLE_LOCKS,
            path: ".github/CODEOWNERS".to_owned(),
        }]
    );
}

/// The limit counts line by line from the top: the first line fits and keeps its locks, the second
/// does not fit in what remains, and only the second is named.
#[test]
fn the_limit_counts_line_by_line_from_the_top() {
    let rules = owners(".github/CODEOWNERS", "*.txt @acme/docs\n*.log @acme/ops\n");
    let txt: Vec<String> = (0..600).map(|i| format!("t{i}.txt")).collect();
    let log: Vec<String> = (0..500).map(|i| format!("l{i}.log")).collect();
    let refs: Vec<&str> = txt.iter().chain(&log).map(String::as_str).collect();
    let files = listing(&refs, &[".git"]);
    let made = plan(&rules, &[], &files);
    assert_eq!(made.files.len(), 600, "{made:?}");
    assert!(made.files.iter().all(|file| file.ends_with(".txt")));
    assert_eq!(made.read_only, 600);
    assert!(made.notices.contains(&PlanNotice::TooMany {
        pattern: "*.log".to_owned(),
        matched: 500,
    }));
}

/// A submodule's `.git` file is a single lock, and it pins the folders above it.
#[test]
fn a_submodule_git_file_is_a_single_lock_and_pins_its_ancestors() {
    let rules = owners(".github/CODEOWNERS", "/docs/ @acme/docs\n");
    let mut files = listing(&[], &[".git"]);
    files.submodule_git.push("vendor/lib/.git".to_owned());
    let made = plan(&rules, &[], &files);
    assert_eq!(made.files, vec!["vendor/lib/.git".to_owned()]);
    assert_eq!(
        made.pins,
        vec!["vendor".to_owned(), "vendor/lib".to_owned()]
    );
}

/// A submodule in an owned folder is locked whole, and it folds with that folder. A free submodule
/// keeps the owned folder above it from folding, and only its `.git` file is locked.
#[test]
fn an_owned_submodule_is_locked_whole_and_a_free_one_stays_writable() {
    let mut files = listing(&["vendor/README"], &[".git", "vendor"]);
    files.submodules.push("vendor/lib".to_owned());
    files.submodule_git.push("vendor/lib/.git".to_owned());

    let above = owners(".github/CODEOWNERS", "/vendor/ @acme/platform\n");
    let made = plan(&above, &[], &files);
    assert_eq!(made.folders, vec![".git".to_owned(), "vendor".to_owned()]);
    assert!(made.files.is_empty(), "{made:?}");
    assert_eq!(made.read_only, 2);

    let alone = owners(".github/CODEOWNERS", "/vendor/lib/ @acme/platform\n");
    let made = plan(&alone, &[], &files);
    assert_eq!(
        made.folders,
        vec![".git".to_owned(), "vendor/lib".to_owned()]
    );
    assert!(made.files.is_empty(), "{made:?}");

    let freed = owners(
        ".github/CODEOWNERS",
        "/vendor/ @acme/platform\n/vendor/lib/\n",
    );
    let made = plan(&freed, &[], &files);
    assert_eq!(made.folders, vec![".git".to_owned()]);
    assert_eq!(
        made.files,
        vec!["vendor/README".to_owned(), "vendor/lib/.git".to_owned()]
    );
}

/// Every ancestor of a locked unit is pinned: the parent of a folded folder, and the parents of a
/// single file.
#[test]
fn every_ancestor_of_a_locked_path_is_pinned() {
    let rules = owners(
        ".github/CODEOWNERS",
        "/docs/guide/ @acme/docs\n*.ts @acme/web\n",
    );
    let files = listing(
        &["docs/guide/a.md", "src/x/a.ts", "src/free.js"],
        &[".git", "docs/guide"],
    );
    let made = plan(&rules, &[], &files);
    assert_eq!(
        made.folders,
        vec![".git".to_owned(), "docs/guide".to_owned()]
    );
    assert_eq!(made.files, vec!["src/x/a.ts".to_owned()]);
    assert_eq!(
        made.pins,
        vec!["docs".to_owned(), "src".to_owned(), "src/x".to_owned()]
    );
}

/// A pod's build context is pinned with its ancestors.
#[test]
fn a_build_context_is_pinned_with_its_ancestors() {
    let rules = owners(".github/CODEOWNERS", "/docs/ @acme/docs\n");
    let files = listing(&[], &[".git", "docs"]);
    let contexts = vec!["services/api/ctx".to_owned()];
    let made = LockPlan::build(Some(&rules), &ids(&[]), &files, &contexts);
    assert_eq!(
        made.pins,
        vec![
            "services".to_owned(),
            "services/api".to_owned(),
            "services/api/ctx".to_owned(),
        ]
    );
}

/// A project without a `CODEOWNERS` record locks only its repository: `.git` whole, reserved (created
/// empty, then locked) when it is missing, and nothing else.
#[test]
fn a_project_without_codeowners_locks_only_git() {
    let missing = listing(&["a.rs"], &[]);
    let made = LockPlan::build(None, &[], &missing, &[]);
    assert_eq!(made.reserved_folders, vec![".git".to_owned()]);
    assert!(made.folders.is_empty() && made.files.is_empty() && made.pins.is_empty());

    let present = listing(&["a.rs"], &[".git"]);
    let made = LockPlan::build(None, &[], &present, &[]);
    assert_eq!(made.folders, vec![".git".to_owned()]);
    assert!(made.reserved_folders.is_empty() && made.files.is_empty());
    assert!(made.locks(".git/hooks/post-checkout"));
    assert!(!made.locks("a.rs"));
}

/// An owned file that does not exist yet cannot be reserved, so it is counted and not locked.
#[test]
fn a_missing_owned_file_is_counted_and_not_reserved() {
    let rules = owners(".github/CODEOWNERS", "/config/.env @acme/platform\n");
    let files = listing(&[], &[".git"]);
    let made = plan(&rules, &[], &files);
    assert!(made.reserved_folders.is_empty(), "{made:?}");
    assert_eq!(made.notices, vec![PlanNotice::MissingFiles { count: 1 }]);
}
