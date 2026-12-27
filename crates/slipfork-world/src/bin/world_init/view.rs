//! The checkout as one locked view (`specs/03` §7.7), held by world-init in its own mount namespace.
//!
//! [`CheckoutView::open`] clones the host checkout once and attaches the clone at `<pods>/.checkout`;
//! every pod binds that path, never the host one. The plan's ancestors are pinned onto themselves,
//! then each locked folder, file and link is bound onto itself too, read-only before it is attached.
//!
//! When the host replaces a locked entry, the kernel drops its mount from every namespace.
//! [`CheckoutView::bind`] then binds the new entry: it runs when the mount table changes (`POLLPRI`
//! on `/proc/self/mountinfo`), and on each tick while a unit is unbound. The view is shared and every
//! pod is its slave (`rootfsPropagation` in the pod's config), so a new lock reaches running pods.
//!
//! No pod launches while a unit is unbound: [`CheckoutView::settle`] retries for [`SETTLE_BUDGET`],
//! then fails.

mod mounts;

use std::ffi::OsStr;
use std::fs::File;
use std::io;
use std::os::fd::{AsRawFd, RawFd};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

use slipfork_world::{HeldFolder, LockPlan, VIEW_DIR};

use crate::{Fault, REMEDY_LOCKS, REMEDY_RUNTIME};

/// Longest a boot, a new plan or a launch waits for the host to finish replacing a locked path.
pub(crate) const SETTLE_BUDGET: Duration = Duration::from_secs(2);
/// The pause between two binds while a unit is unbound.
const SETTLE_STEP: Duration = Duration::from_millis(20);

/// One path of the plan and how it is bound onto itself.
struct Unit {
    rel: String,
    /// A lock refuses writes. A pin does not: it only answers `EBUSY` to a rename or a delete.
    read_only: bool,
}

/// The checkout as the pods see it, with the lock plan applied.
pub(crate) struct CheckoutView {
    root: PathBuf,
    project: HeldFolder,
    plan: LockPlan,
    /// Polled for `POLLPRI`: the kernel raises it whenever this namespace's mount table changes.
    mountinfo: File,
    /// The first unit the last bind could not place, and why.
    unbound: Option<(String, io::Error)>,
}

impl CheckoutView {
    /// Attaches the checkout at `<pods>/.checkout` and applies `plan` there, every unit of it.
    pub(crate) fn open(pods_root: &Path, project: &Path, plan: LockPlan) -> Result<Self, Fault> {
        let root = pods_root.join(VIEW_DIR);
        std::fs::create_dir_all(&root)
            .map_err(|source| Fault::cause("checkout view folder", REMEDY_RUNTIME, source))?;
        let project = HeldFolder::open(project)
            .map_err(|source| Fault::cause("checkout open", REMEDY_RUNTIME, source))?;
        let mountinfo = File::open("/proc/self/mountinfo")
            .map_err(|source| Fault::cause("mount table open", REMEDY_RUNTIME, source))?;
        let mut view = Self {
            root,
            project,
            plan,
            mountinfo,
            unbound: None,
        };
        // The whole checkout is cloned first. A plan that locks all of it is read-only before the
        // clone is attached, so no pod ever sees it writable.
        let tree = mounts::clone_tree(&view.project)
            .map_err(|source| Fault::cause("checkout clone", REMEDY_RUNTIME, source))?;
        if view.plan.whole() {
            mounts::seal(&tree, true)
                .map_err(|source| Fault::cause("checkout read-only", REMEDY_RUNTIME, source))?;
        }
        let target = HeldFolder::open(&view.root)
            .map_err(|source| Fault::cause("checkout view folder", REMEDY_RUNTIME, source))?;
        mounts::attach(&tree, &target)
            .map_err(|source| Fault::cause("checkout attach", REMEDY_RUNTIME, source))?;
        mounts::share(&view.root)
            .map_err(|source| Fault::cause("checkout propagation", REMEDY_RUNTIME, source))?;
        view.settle()?;
        Ok(view)
    }

    /// The descriptor to poll for mount table changes.
    pub(crate) fn mount_fd(&self) -> RawFd {
        self.mountinfo.as_raw_fd()
    }

    /// The first unit the last bind could not place and why, as one line; `None` when all are bound.
    pub(crate) fn unbound(&self) -> Option<String> {
        self.unbound
            .as_ref()
            .map(|(rel, cause)| format!("lock `{rel}` ({cause})"))
    }

    /// Takes a new plan; [`Self::settle`] binds the units it adds. A lock already in the view is
    /// never removed; a restart of the world drops it.
    pub(crate) fn replan(&mut self, plan: LockPlan) {
        self.plan = plan;
    }

    /// Binds until every unit is in the view, and fails when one still is not after
    /// [`SETTLE_BUDGET`]: the host may be in the middle of replacing it.
    pub(crate) fn settle(&mut self) -> Result<(), Fault> {
        let deadline = Instant::now() + SETTLE_BUDGET;
        loop {
            self.bind()?;
            match self.unbound() {
                None => return Ok(()),
                Some(unbound) if Instant::now() >= deadline => {
                    return Err(Fault::new(unbound, REMEDY_LOCKS));
                }
                Some(_) => thread::sleep(SETTLE_STEP),
            }
        }
    }

    /// Binds each unit of the plan that the view does not show, which includes each one the host
    /// replaced. A unit the host is still replacing is recorded as unbound, for the next tick.
    pub(crate) fn bind(&mut self) -> Result<(), Fault> {
        self.unbound = None;
        self.reserve()?;
        let table = mounts::MountTable::read()
            .map_err(|source| Fault::cause("mount table read", REMEDY_RUNTIME, source))?;
        let view = HeldFolder::open(&self.root)
            .map_err(|source| Fault::cause("checkout view folder", REMEDY_RUNTIME, source))?;
        for unit in self.units() {
            let point = self.root.join(&unit.rel);
            let bound = if unit.read_only {
                table.locked(&point)
            } else {
                table.pinned(&point)
            };
            if bound {
                continue;
            }
            match bind_unit(&view, &unit) {
                Ok(()) => {}
                Err(source) if transient(&source) => {
                    self.unbound.get_or_insert((unit.rel, source));
                }
                Err(source) => {
                    return Err(Fault::cause(
                        format!("lock `{}`", unit.rel),
                        REMEDY_RUNTIME,
                        source,
                    ));
                }
            }
        }
        Ok(())
    }

    /// Creates the folders and files the plan reserves on the host, empty, before they are locked.
    /// One that cannot be created yet stays missing, so its bind records it as unbound.
    fn reserve(&self) -> Result<(), Fault> {
        let folders = self.plan.reserved_folders.iter().map(|dir| (dir, false));
        let files = self.plan.reserved_files.iter().map(|file| (file, true));
        for (rel, file) in folders.chain(files) {
            match self.reserve_one(Path::new(rel), file) {
                Err(source) if !transient(&source) => {
                    return Err(Fault::cause(
                        format!("reserve `{rel}`"),
                        REMEDY_RUNTIME,
                        source,
                    ));
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// Creates one reserved path, and each folder above it that is missing. Whatever already sits at
    /// that path is kept, and locked as it is.
    fn reserve_one(&self, rel: &Path, file: bool) -> io::Result<()> {
        if self.project.handle(rel).is_ok() {
            return Ok(());
        }
        let folder = if file { rel.parent() } else { Some(rel) };
        let mut above = PathBuf::new();
        for part in folder.unwrap_or(Path::new("")).components() {
            above.push(part);
            self.project.ensure(&above)?;
        }
        if !file {
            return Ok(());
        }
        match self.project.create_file(rel) {
            Err(source) if source.kind() != io::ErrorKind::AlreadyExists => Err(source),
            _ => Ok(()),
        }
    }

    /// The units of the plan in bind order: pins first, so a locked folder is never cloned from a
    /// pin that already has a lock beneath it.
    fn units(&self) -> Vec<Unit> {
        let unit = |read_only| {
            move |rel: &String| Unit {
                rel: rel.clone(),
                read_only,
            }
        };
        let locks = self
            .plan
            .folders
            .iter()
            .filter(|dir| !dir.is_empty())
            .chain(&self.plan.reserved_folders)
            .chain(&self.plan.files)
            .chain(&self.plan.reserved_files);
        self.plan
            .pins
            .iter()
            .map(unit(false))
            .chain(locks.map(unit(true)))
            .collect()
    }
}

/// Binds one unit onto itself, read-only where it locks. The entry is opened once and is both the
/// source and the target, so an entry the host replaces meanwhile is never shown over the new one:
/// the kernel refuses to mount on a removed entry (`ENOENT`), and the next tick binds the new one.
///
/// The entry is bound as what it is. A link is locked itself, never followed: a pod can neither remove
/// nor repoint it, and what it leads to keeps its own rule. Only a repository must not be a link,
/// because a lock on that link would leave the repository writable.
fn bind_unit(view: &HeldFolder, unit: &Unit) -> io::Result<()> {
    let rel = Path::new(&unit.rel);
    let entry = view.handle(rel)?;
    if rel.file_name() == Some(OsStr::new(".git")) && entry.metadata()?.is_symlink() {
        return Err(io::Error::from_raw_os_error(libc::ELOOP));
    }
    let tree = mounts::clone_tree(&entry)?;
    mounts::seal(&tree, unit.read_only)?;
    mounts::attach(&tree, &entry)
}

/// Whether a failed bind can succeed on a later tick, because the host is replacing the path or a
/// folder above it. Anything else is a fault.
///
/// `ENOENT`, `ENOTDIR` and `ELOOP` say that the path is gone, or that a folder above it is now a file
/// or a link. `EAGAIN` is a lookup that raced a rename. `EINVAL` is an entry opened through a pin
/// that the host's change took down before the clone.
fn transient(error: &io::Error) -> bool {
    matches!(
        error.raw_os_error(),
        Some(libc::ENOENT | libc::ENOTDIR | libc::ELOOP | libc::EAGAIN | libc::EINVAL)
    )
}
