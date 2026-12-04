//! Reporting and guarding of untracked fork checkouts (`specs/03` §7.4): converge reports an
//! orphan `.forks/<name>` and never removes a checkout that holds work.

use std::fs;
use std::io;
use std::path::Path;

use slipfork_world::{BtrfsEngine, Dirtiness, WorldEngine, is_subvolume_path};

use super::super::lifecycle::core::Core;
use super::{is_not_found, one_line};

impl Core {
    /// Removes a fork checkout that holds nothing but `.partial-*` leftovers (or nothing at all).
    ///
    /// Any other entry is real work: the directory is reported and left on disk, whatever the
    /// caller planned. An unreadable directory fails closed the same way.
    pub(super) fn remove_checkout(&self, path: &Path, engine: &BtrfsEngine) {
        match fs::read_dir(path) {
            Ok(entries) => {
                // An unreadable entry counts as work: never delete what cannot be proven empty.
                let holds_work = entries.into_iter().any(|entry| {
                    !entry.is_ok_and(|entry| {
                        entry.file_name().to_string_lossy().starts_with(".partial-")
                    })
                });
                if holds_work {
                    Self::report_held(path);
                    return;
                }
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => {
                Self::note(&format!("cannot inspect `{}`: {error}", path.display()));
                return;
            }
        }
        if is_subvolume_path(path).unwrap_or(false) {
            match engine.destroy(path, Dirtiness::Clean, true) {
                Ok(()) => {}
                Err(error) if is_not_found(&error) => {}
                Err(error) => Self::note(&format!(
                    "remove `{}`: {}",
                    path.display(),
                    one_line(&error.to_string())
                )),
            }
            return;
        }
        match fs::remove_dir_all(path) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => Self::note(&format!("remove `{}`: {error}", path.display())),
        }
    }

    /// Reports a `.forks/<name>` checkout with no row and no Forkfile. The remedies are the ones
    /// the binary performs: a restored Forkfile is adopted by the next `up` (pinned by
    /// `restoring_the_forkfile_adopts_the_orphan_on_the_next_up`); `slipfork fork` refuses an
    /// existing name, and its `drop -f` remedy would delete the work, so it is never printed.
    ///
    /// The daemon log keeps the report, and the verb that converged streams the same two lines.
    pub(super) fn report_untracked(&mut self, path: &Path) {
        let shown = path.display();
        let summary = format!("`{shown}` has no fork row and was left on disk");
        let next = format!(
            "next: add its Forkfile back and run `slipfork up` to adopt it, or remove it by hand: rm -rf {shown}"
        );
        eprintln!("slipfork daemon: converge: {summary}");
        eprintln!("{next}");
        self.note_converge(format!("warning: {summary}\n{next}"));
    }

    /// Reports a directory holding real work that converge will not remove.
    fn report_held(path: &Path) {
        eprintln!(
            "slipfork daemon: converge: `{}` holds files and was left on disk",
            path.display()
        );
        eprintln!("next: remove it by hand: rm -rf {}", path.display());
    }
}
