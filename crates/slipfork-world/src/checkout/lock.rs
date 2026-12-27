//! The lock plan of one fork (`specs/03` §7.7), as plain values.
//!
//! [`LockPlan::build`] takes the fork's frozen `CODEOWNERS`, the identities that hold it, and its
//! file list, and decides what the locked view takes: whole folders, single files (at most
//! [`MAX_SINGLE_LOCKS`]), the ancestors to pin, and the paths the rules own that do not exist yet.
//! It touches neither the disk nor a mount; `world-init` applies the plan.
//!
//! Git lists no file inside a submodule, so a submodule counts as one entry: it is locked whole when a
//! new file in it would be locked, and it keeps the folder above it from folding when it is free.

#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use slipfork_vcs::{CheckoutListing, CodeOwners};

/// The most single-file locks one fork places, counted line by line from the top of `CODEOWNERS`.
pub const MAX_SINGLE_LOCKS: usize = 1000;

/// A name no pattern is written for, so a rule's answer for it is its answer for a new file.
const PROBE: &str = ".slipfork-probe";

/// What one fork locks, pins and reserves. Paths are root-relative with `/` separators; the
/// checkout root is `""`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct LockPlan {
    /// Folders locked as a whole; `[""]` when the whole checkout is locked.
    pub folders: Vec<String>,
    /// Files locked one by one, submodule `.git` files included.
    pub files: Vec<String>,
    /// Every ancestor of a locked path, and every build context, bound onto itself.
    pub pins: Vec<String>,
    /// `.git` when it is missing, and owned folders that do not exist yet: created empty, then locked.
    pub reserved_folders: Vec<String>,
    /// `CODEOWNERS` places GitHub reads before the one in use, while missing: created as empty folders,
    /// then locked. Git lists no empty folder, so the place never reads as a file. The key stays
    /// `reserved_files` on the wire: a running 0.2.0 `world-init` requires it to parse the plan.
    #[serde(rename = "reserved_files")]
    pub reserved_places: Vec<String>,
    /// How many files are read-only in the fork, folded or single.
    pub read_only: usize,
    /// What `fork` tells the person about the plan.
    pub notices: Vec<PlanNotice>,
}

/// One fact about a plan, for `fork` to render.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum PlanNotice {
    /// Every file is read-only, because the rule that owns the whole project holds it.
    WholeProject {
        pattern: String,
        owners: Vec<String>,
        path: String,
        line: usize,
    },
    /// Files are read-only in the fork.
    ReadOnly { count: usize, path: String },
    /// Owned files that do not exist yet; they are not locked.
    MissingFiles { count: usize },
    /// A wildcard line over the limit: its files are not locked.
    TooMany { pattern: String, matched: usize },
}

impl LockPlan {
    /// Whether the whole checkout is locked: every path is read-only in the view.
    #[must_use]
    pub fn whole(&self) -> bool {
        self.folders.iter().any(String::is_empty)
    }

    /// Whether `rel` (a root-relative path, `""` for the root) is read-only in the view: it lies
    /// under a locked or reserved folder, or it is a locked file.
    #[must_use]
    pub fn locks(&self, rel: &str) -> bool {
        self.folders
            .iter()
            .chain(&self.reserved_folders)
            .chain(&self.reserved_places)
            .any(|dir| within(rel, dir))
            || self.files.iter().any(|file| file == rel)
    }

    /// Decides the plan of a fork from its frozen `owners`, the `identities` that hold it, its
    /// checkout `listing`, and the pod build contexts it pins. Without a `CODEOWNERS` record the
    /// plan is empty, so such a fork is created as it always was.
    #[must_use]
    pub fn build(
        owners: Option<&CodeOwners>,
        identities: &[String],
        listing: &CheckoutListing,
        build_contexts: &[String],
    ) -> Self {
        let Some(owners) = owners else {
            return Self::without_rules(listing, build_contexts);
        };
        let ctx = Ctx::new(owners, identities, listing);
        let settled = ctx.settle(listing);
        let whole = settled.folded.iter().any(String::is_empty);
        let mut plan = Self {
            folders: if whole {
                vec![String::new()]
            } else {
                settled.folded.clone()
            },
            ..Self::default()
        };

        let mut files: BTreeSet<String> = settled
            .singles
            .iter()
            .map(|(file, _)| file.clone())
            .collect();
        files.extend(
            listing
                .submodule_git
                .iter()
                .filter(|path| !within_any(path.as_str(), &settled.folded))
                .cloned(),
        );
        plan.files = files.into_iter().collect();

        lock_git(listing, whole, &mut plan);
        plan.folders.sort();

        let mut missing = 0;
        for literal in owners.literal_paths() {
            // An unchecked-out submodule is an empty folder that the fold above already locks.
            if !literal.anchored
                || listing.present.contains(&literal.path)
                || listing.submodules.contains(&literal.path)
            {
                continue;
            }
            if literal.folder {
                if ctx.probe_locked(&literal.path) {
                    plan.reserved_folders.push(literal.path);
                }
            } else if lock_line(owners, identities, &literal.path).is_some() {
                missing += 1;
            }
        }
        plan.reserved_folders.sort();
        plan.reserved_folders.dedup();
        plan.reserved_places = owners
            .earlier_locations()
            .into_iter()
            .filter(|place| {
                !listing.present.contains(*place)
                    && !listing.submodules.iter().any(|dir| dir.as_str() == *place)
            })
            .map(str::to_owned)
            .collect();

        plan.pins = pins_for(&plan, build_contexts);

        plan.read_only = settled.live.len()
            + listing
                .submodules
                .iter()
                .filter(|root| ctx.probe_locked(root))
                .count();
        if whole {
            if let Some(governing) = owners.governing(PROBE) {
                plan.notices.push(PlanNotice::WholeProject {
                    pattern: governing.pattern,
                    owners: governing.owners,
                    path: owners.path().to_owned(),
                    line: governing.line,
                });
            }
        }
        if plan.read_only > 0 {
            plan.notices.push(PlanNotice::ReadOnly {
                count: plan.read_only,
                path: owners.path().to_owned(),
            });
        }
        if missing > 0 {
            plan.notices
                .push(PlanNotice::MissingFiles { count: missing });
        }
        for line in &settled.rejected {
            plan.notices.push(PlanNotice::TooMany {
                pattern: owners.pattern_at(*line).unwrap_or_default().to_owned(),
                matched: ctx
                    .candidates
                    .iter()
                    .filter(|file| owners.line_matches(*line, file))
                    .count(),
            });
        }
        plan
    }
}

impl LockPlan {
    /// A fork with no rules still locks its repository: `.git` whole (reserved when missing), and
    /// each submodule's `.git` file. No identity may write a repository from inside a world.
    fn without_rules(listing: &CheckoutListing, build_contexts: &[String]) -> Self {
        let mut plan = Self {
            files: listing
                .submodule_git
                .iter()
                .cloned()
                .collect::<BTreeSet<String>>()
                .into_iter()
                .collect(),
            ..Self::default()
        };
        lock_git(listing, false, &mut plan);
        plan.pins = pins_for(&plan, build_contexts);
        plan
    }
}

/// `.git` as the repository: reserved (created empty, then locked) when missing, and locked whole
/// unless the plan already locks the whole checkout.
fn lock_git(listing: &CheckoutListing, whole: bool, plan: &mut LockPlan) {
    // A checkout inside another repository has no repository of its own to lock or reserve.
    if !listing.own_git {
        return;
    }
    if !listing.present.contains(".git") {
        plan.reserved_folders.push(".git".to_owned());
    } else if !whole {
        plan.folders.push(".git".to_owned());
    }
}

/// Every ancestor of a planned unit, and every build context, bound onto itself.
fn pins_for(plan: &LockPlan, build_contexts: &[String]) -> Vec<String> {
    let units = plan
        .folders
        .iter()
        .chain(&plan.files)
        .chain(&plan.reserved_folders)
        .chain(&plan.reserved_places)
        .chain(build_contexts);
    let mut pins: BTreeSet<String> = units.flat_map(|unit| ancestors(unit)).collect();
    pins.extend(
        build_contexts
            .iter()
            .filter(|context| !context.is_empty())
            .cloned(),
    );
    pins.into_iter().collect()
}

/// The inputs the plan decides from, and the files it may lock.
struct Ctx<'a> {
    owners: &'a CodeOwners,
    identities: &'a [String],
    /// Every file the plan may lock: the listing's files, and the rules file in use when it exists.
    candidates: BTreeSet<String>,
    /// Each candidate the rules lock, with the line that locks it; `None` for the rules file when no
    /// line gives it an owner, which locks it in every fork.
    locked: BTreeMap<String, Option<usize>>,
}

/// The fixed point of the limit: which files stay locked, which folders fold, and which lines were
/// over the budget.
struct Settled {
    /// Every locked file that is not rejected by the limit, folded or single.
    live: BTreeSet<String>,
    /// The folders locked whole, shallowest first; `""` is the whole checkout.
    folded: Vec<String>,
    /// The locked files outside a folded folder, with the line that locks each.
    singles: Vec<(String, Option<usize>)>,
    /// The wildcard lines over the limit: their files are not locked.
    rejected: BTreeSet<usize>,
}

impl<'a> Ctx<'a> {
    fn new(owners: &'a CodeOwners, identities: &'a [String], listing: &CheckoutListing) -> Self {
        let mut candidates: BTreeSet<String> = listing.files.iter().cloned().collect();
        if listing.present.contains(owners.path()) {
            candidates.insert(owners.path().to_owned());
        }
        let locked = candidates
            .iter()
            .filter_map(|file| lock_line(owners, identities, file).map(|line| (file.clone(), line)))
            .collect();
        Self {
            owners,
            identities,
            candidates,
            locked,
        }
    }

    /// Whether a new file directly in `dir` (`""` for the root) would be locked.
    fn probe_locked(&self, dir: &str) -> bool {
        let probe = if dir.is_empty() {
            PROBE.to_owned()
        } else {
            format!("{dir}/{PROBE}")
        };
        lock_line(self.owners, self.identities, &probe).is_some()
    }

    /// Folds and limits until no wildcard line is over the budget. A line over the budget gives up
    /// its single-file locks, so the folds are decided again without its files.
    fn settle(&self, listing: &CheckoutListing) -> Settled {
        let mut rejected = BTreeSet::new();
        loop {
            let live: BTreeSet<String> = self
                .locked
                .iter()
                .filter(|(_, line)| !line.is_some_and(|line| rejected.contains(&line)))
                .map(|(file, _)| file.clone())
                .collect();
            let folded = self.fold(&live, &listing.submodules);
            let singles: Vec<(String, Option<usize>)> = live
                .iter()
                .filter(|file| !within_any(file.as_str(), &folded))
                .map(|file| (file.clone(), self.locked[file]))
                .collect();
            let fixed = singles.iter().filter(|(_, line)| line.is_none()).count()
                + listing
                    .submodule_git
                    .iter()
                    .filter(|path| !within_any(path.as_str(), &folded))
                    .count();
            let mut budget = MAX_SINGLE_LOCKS.saturating_sub(fixed);
            let mut per_line: BTreeMap<usize, usize> = BTreeMap::new();
            for (_, line) in &singles {
                if let Some(line) = line {
                    *per_line.entry(*line).or_default() += 1;
                }
            }
            let over: Vec<usize> = per_line
                .into_iter()
                .filter_map(|(line, count)| {
                    if count <= budget {
                        budget -= count;
                        None
                    } else {
                        Some(line)
                    }
                })
                .collect();
            if over.is_empty() {
                return Settled {
                    live,
                    folded,
                    singles,
                    rejected,
                };
            }
            rejected.extend(over);
        }
    }

    /// The folders locked whole: every candidate and submodule under them is live, and a new file in
    /// them is locked too. The shallowest such folder wins, so no folded folder sits inside another.
    fn fold(&self, live: &BTreeSet<String>, submodules: &[String]) -> Vec<String> {
        let mut total: BTreeMap<String, usize> = BTreeMap::new();
        let mut kept: BTreeMap<String, usize> = BTreeMap::new();
        total.entry(String::new()).or_default();
        let mut count = |dir: String, is_live: bool| {
            *total.entry(dir.clone()).or_default() += 1;
            if is_live {
                *kept.entry(dir).or_default() += 1;
            }
        };
        for file in &self.candidates {
            let is_live = live.contains(file);
            for dir in std::iter::once(String::new()).chain(ancestors(file)) {
                count(dir, is_live);
            }
        }
        for root in submodules {
            let is_live = self.probe_locked(root);
            for dir in [String::new(), root.clone()]
                .into_iter()
                .chain(ancestors(root))
            {
                count(dir, is_live);
            }
        }
        let mut dirs: Vec<String> = total.keys().cloned().collect();
        dirs.sort_by_key(|dir| (depth(dir), dir.clone()));
        let mut folded: Vec<String> = Vec::new();
        for dir in dirs {
            if folded.iter().any(|outer| within(&dir, outer)) {
                continue;
            }
            let whole = total[&dir] == kept.get(&dir).copied().unwrap_or(0);
            if whole && self.probe_locked(&dir) {
                folded.push(dir);
            }
        }
        folded
    }
}

/// The line that locks `file`: `Some(Some(line))` for a file a line owns and the fork does not hold,
/// `Some(None)` for the rules file, or a file at a place GitHub reads before it, when no line gives it
/// an owner, and `None` when the fork may change the file.
fn lock_line(owners: &CodeOwners, identities: &[String], file: &str) -> Option<Option<usize>> {
    match owners.governing(file) {
        Some(governing) if !governing.owners.is_empty() => {
            (!owners.may_change(file, identities)).then_some(Some(governing.line))
        }
        _ => {
            let codeowners = file == owners.path() || owners.earlier_locations().contains(&file);
            codeowners.then_some(None)
        }
    }
}

/// Every proper ancestor folder of `path`, shallowest first; the root is not one of them.
fn ancestors(path: &str) -> impl Iterator<Item = String> + '_ {
    path.match_indices('/')
        .map(move |(index, _)| path[..index].to_owned())
}

/// Whether `path` lies under `dir`; the checkout root (`""`) holds every path.
fn within(path: &str, dir: &str) -> bool {
    dir.is_empty()
        || path
            .strip_prefix(dir)
            .is_some_and(|rest| rest.starts_with('/'))
}

fn within_any(path: &str, dirs: &[String]) -> bool {
    dirs.iter().any(|dir| within(path, dir))
}

fn depth(dir: &str) -> usize {
    if dir.is_empty() {
        0
    } else {
        dir.matches('/').count() + 1
    }
}
