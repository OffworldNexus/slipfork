//! Per-launch context pins: every context folder a pod binds is opened beneath its project and
//! bind-mounted from that descriptor, so the pod gets the folder that was checked. Each `crun` call
//! pins again, so a folder recreated since the last launch is the one the next pod sees. The pin is
//! taken down as soon as `crun` returns; the pod keeps its own mount of the folder.

use std::ffi::CString;
use std::fs;
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use slipfork_world::{Bind, BindSource, CONTEXT_REMEDY, ContextRefusal, HeldFolder, leaves_folder};

use crate::Fault;

/// One context bind of a pod: its position in the config (the pin's directory name) and the folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Pin {
    index: usize,
    rel: PathBuf,
}

/// The context binds of one pod, in the order its config lists them.
pub(crate) fn pins_of(binds: &[Bind]) -> Vec<Pin> {
    binds
        .iter()
        .enumerate()
        .filter_map(|(index, bind)| match &bind.source {
            BindSource::Context { rel, .. } => Some(Pin {
                index,
                rel: rel.clone(),
            }),
            BindSource::Host(_) | BindSource::Checkout | BindSource::Bundle(_) => None,
        })
        .collect()
}

/// The pins one `crun` call holds; dropping it takes every one of them down.
pub(crate) struct Held {
    mounts: Vec<PathBuf>,
}

/// Opens every context folder of `pins` beneath the checkout view and binds it at
/// `<bundle>/pins/<index>` with the locks beneath it, as a slave of the view: a lock bound again later
/// reaches the pod's copy, and taking the pin down reaches neither the view nor the pod.
pub(crate) fn hold(bundle: &Path, pins: &[Pin], checkout: &Path) -> Result<Held, Fault> {
    let mut held = Held { mounts: Vec::new() };
    for pin in pins {
        let target = bundle.join("pins").join(pin.index.to_string());
        let action = format!("pod context `{}` pin", pin.rel.display());
        fs::create_dir_all(&target)
            .map_err(|source| Fault::cause(action.clone(), CONTEXT_REMEDY, source))?;
        let folder = HeldFolder::open(checkout)
            .and_then(|view| view.folder(&pin.rel))
            .map_err(|source| pin_fault(&pin.rel, source))?;
        // Recorded before the bind, so a bind that fails halfway is still taken down.
        held.mounts.push(target.clone());
        bind_folder(&folder, &target)
            .map_err(|source| Fault::cause(action, CONTEXT_REMEDY, source))?;
    }
    Ok(held)
}

impl Drop for Held {
    fn drop(&mut self) {
        for target in self.mounts.drain(..).rev() {
            if let Err(error) = detach(&target)
                && error.raw_os_error() != Some(libc::EINVAL)
            {
                eprintln!(
                    "world init: context pin `{}` was not released: {error}",
                    target.display()
                );
            }
        }
    }
}

/// The refusal for a pin whose folder is a link, or resolves outside the project. Any other failure
/// keeps its own cause.
fn pin_fault(rel: &Path, source: io::Error) -> Fault {
    if leaves_folder(&source) {
        let refusal = ContextRefusal::of("pod context", rel, &source);
        return Fault::new(refusal.message, CONTEXT_REMEDY);
    }
    let action = format!("pod context `{}` pin", rel.display());
    Fault::cause(action, CONTEXT_REMEDY, source)
}

/// Binds the held folder and every mount beneath it at `target`, as slaves of the view.
#[allow(unsafe_code)]
fn bind_folder(folder: &HeldFolder, target: &Path) -> io::Result<()> {
    let source = c_string(format!("/proc/self/fd/{}", folder.as_raw_fd()).as_bytes())?;
    let target_c = c_string(target.as_os_str().as_bytes())?;
    // SAFETY: both strings are NUL-terminated and outlive the call; `folder` stays open across it,
    // so the source is the folder that was opened, whatever its path now names.
    let bound = unsafe {
        libc::mount(
            source.as_ptr(),
            target_c.as_ptr(),
            std::ptr::null(),
            libc::MS_BIND | libc::MS_REC,
            std::ptr::null(),
        )
    };
    if bound != 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `target_c` is NUL-terminated and names the mount made above.
    let slave = unsafe {
        libc::mount(
            std::ptr::null(),
            target_c.as_ptr(),
            std::ptr::null(),
            libc::MS_SLAVE | libc::MS_REC,
            std::ptr::null(),
        )
    };
    if slave != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Lazily unmounts one pin.
#[allow(unsafe_code)]
fn detach(target: &Path) -> io::Result<()> {
    let target_c = c_string(target.as_os_str().as_bytes())?;
    // SAFETY: `target_c` is NUL-terminated; `MNT_DETACH` only detaches the pin's own mount.
    if unsafe { libc::umount2(target_c.as_ptr(), libc::MNT_DETACH) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn c_string(bytes: &[u8]) -> io::Result<CString> {
    CString::new(bytes).map_err(|_| io::Error::from_raw_os_error(libc::EINVAL))
}

/// Removes a pod's bundle, unless a pin is still mounted inside it, or its pins cannot be listed.
/// Each pin directory is removed with `rmdir`, which fails on a mount point whatever filesystem the
/// checkout is on; a recursive removal would walk through a live pin into the project folder.
pub(crate) fn remove_bundle(bundle: &Path) {
    if let Err(error) = remove_pins(&bundle.join("pins")) {
        eprintln!(
            "world init: `{}` may still hold a context pin ({error}), so it is kept",
            bundle.display()
        );
        return;
    }
    let _ = fs::remove_dir_all(bundle);
}

/// Removes every pin directory; a bundle without pins has nothing to remove.
fn remove_pins(pins: &Path) -> io::Result<()> {
    let entries = match fs::read_dir(pins) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    for entry in entries {
        fs::remove_dir(entry?.path())?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::remove_bundle;

    /// A bundle whose pins cannot be listed, or are not empty, is kept; any other bundle goes.
    #[test]
    fn a_bundle_is_removed_only_once_its_pins_are_gone() {
        let lab = tempfile::TempDir::new_in("/var/tmp").expect("disk-backed lab");
        let bundle = lab.path().join("web");
        fs::create_dir_all(&bundle).expect("create the bundle");
        fs::write(bundle.join("pins"), b"").expect("a `pins` that cannot be listed");
        remove_bundle(&bundle);
        assert!(bundle.exists(), "unlistable pins keep the bundle");

        fs::remove_file(bundle.join("pins")).expect("drop the file");
        fs::create_dir_all(bundle.join("pins/0/shown")).expect("a pin that still shows a folder");
        remove_bundle(&bundle);
        assert!(
            bundle.exists() && bundle.join("pins/0/shown").exists(),
            "a non-empty pin folder keeps the bundle"
        );

        fs::remove_dir(bundle.join("pins/0/shown")).expect("release the pin");
        remove_bundle(&bundle);
        assert!(!bundle.exists(), "a bundle with released pins is removed");
    }
}
