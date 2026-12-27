//! The OCI `config.json` of one pod: its mounts, its identity and its namespaces, as one JSON value.

use std::path::Path;

use serde_json::json;

use super::{BindSource, PodHost, PodSpec};
use crate::LockPlan;
use crate::pod_env::{PodIdentityMapping, merged_env};

/// Whether a bind's source is read-only in the locked view: the checkout when the whole of it is
/// locked, a context folder or file the plan locks, never a host path or a bundle file.
fn locked(source: &BindSource, locks: &LockPlan) -> bool {
    match source {
        BindSource::Checkout => locks.whole(),
        BindSource::Context { rel, .. } => {
            // `LockPlan::locks` answers for what lies beneath a locked folder. A context that is
            // the locked folder itself is locked too, and crun needs its own `ro` for it.
            let key = plan_key(rel);
            locks
                .folders
                .iter()
                .chain(&locks.reserved_folders)
                .chain(&locks.reserved_places)
                .any(|dir| *dir == key)
                || locks.locks(&key)
        }
        BindSource::Host(_) | BindSource::Bundle(_) => false,
    }
}

/// A checkout-relative path as the lock plan spells it: `/`-separated, `""` for the root.
fn plan_key(rel: &Path) -> String {
    rel.components()
        .filter_map(|part| part.as_os_str().to_str())
        .collect::<Vec<_>>()
        .join("/")
}

/// Renders the minimal OCI config: no `network` entry, so the world's network namespace; user,
/// pid, mount, ipc and uts are listed as pod namespaces.
pub(super) fn config(
    spec: &PodSpec,
    host: &PodHost,
    pod: &PodIdentityMapping,
    bundle: &Path,
    passwd: Option<&Path>,
    hosts: &Path,
    workdir: &Path,
) -> serde_json::Value {
    let env = merged_env(spec, pod, host.uid);
    let mut mounts = vec![
        json!({"destination": "/proc", "type": "proc", "source": "proc"}),
        json!({
            "destination": "/dev",
            "type": "tmpfs",
            "source": "tmpfs",
            "options": ["nosuid", "strictatime", "mode=755", "size=65536k"]
        }),
        // `crun exec --tty` allocates `/dev/ptmx` inside the pod mount namespace, so the pod
        // needs its own devpts instance; without it every real-PTY `slipfork shell` fails with
        // `open /dev/ptmx: No such file or directory`.
        json!({
            "destination": "/dev/pts",
            "type": "devpts",
            "source": "devpts",
            "options": ["nosuid", "noexec", "newinstance", "ptmxmode=0666", "mode=0620"]
        }),
        json!({
            "destination": "/dev/shm",
            "type": "tmpfs",
            "source": "shm",
            "options": ["nosuid", "noexec", "nodev", "mode=1777", "size=65536k"]
        }),
        json!({
            "destination": "/etc/hosts",
            "type": "bind",
            "source": hosts,
            "options": ["ro", "rbind"]
        }),
    ];
    // Only a synthetic identity shadows the image's account database; a real account keeps the
    // image's own `/etc/passwd` and `/etc/group` untouched.
    if let Some(passwd) = passwd {
        mounts.push(json!({
            "destination": "/etc/passwd",
            "type": "bind",
            "source": passwd,
            "options": ["ro", "rbind"]
        }));
        mounts.push(json!({
            "destination": "/etc/group",
            "type": "bind",
            "source": bundle.join("group"),
            "options": ["ro", "rbind"]
        }));
    }
    if let Some(resolv_conf) = &host.resolv_conf {
        mounts.push(json!({
            "destination": "/etc/resolv.conf",
            "type": "bind",
            "source": resolv_conf,
            "options": ["ro", "rbind"]
        }));
    }
    for (index, bind) in spec.binds.iter().enumerate() {
        let source = match &bind.source {
            BindSource::Host(path) => path.clone(),
            BindSource::Checkout => host.checkout.clone().unwrap_or_default(),
            BindSource::Bundle(name) => bundle.join(name),
            BindSource::Context { .. } => bundle.join("pins").join(index.to_string()),
        };
        let mut options = vec!["rbind"];
        // `crun` clears `ro` on the top mount of a bind that does not ask for it, so a source the
        // lock plan locks asks for `ro` here, whatever the spec says.
        if bind.read_only || locked(&bind.source, &host.locks) {
            options.push("ro");
        }
        mounts.push(json!({
            "destination": bind.destination,
            "type": "bind",
            "source": source,
            "options": options
        }));
    }
    let capabilities = pod.identity.capabilities();
    json!({
        "ociVersion": "1.0.2",
        "process": {
            "terminal": false,
            "user": {"uid": pod.identity.uid, "gid": pod.identity.gid},
            "args": spec.argv,
            "env": env,
            // Deterministic 0022 creation modes, exactly like Docker/podman: never inherit the
            // daemon's umask, and never express it as an `env` entry.
            "umask": crate::identity::PROCESS_UMASK,
            "cwd": workdir,
            "capabilities": {
                "bounding": capabilities,
                "effective": capabilities,
                "permitted": capabilities,
                "inheritable": [],
                "ambient": []
            },
            // The same always-on rule as build steps: a service never escalates through a setuid
            // binary, while the capability set above still applies.
            "noNewPrivileges": true
        },
        "root": {"path": spec.rootfs, "readonly": false},
        "hostname": spec.id,
        "mounts": mounts,
        "linux": {
            // `crun` makes every mount of the pod private by default, and a lock world-init binds
            // again after a host `git switch` would never reach a running pod.
            "rootfsPropagation": "rslave",
            "namespaces": [
                {"type": "user"},
                {"type": "pid"},
                {"type": "mount"},
                {"type": "ipc"},
                {"type": "uts"}
            ],
            "uidMappings": [{"containerID": pod.identity.uid, "hostID": host.uid, "size": 1}],
            "gidMappings": [{"containerID": pod.identity.gid, "hostID": host.gid, "size": 1}],
            "maskedPaths": [],
            "readonlyPaths": []
        },
        "annotations": {"slipfork.pod": spec.id}
    })
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;

    use serde_json::{Value, json};
    use tempfile::TempDir;

    use crate::LockPlan;
    use crate::pod::{Bind, BindSource, PodHost, PodSpec, write_bundle};

    /// The `/project` mount of a pod whose subfolder context `api` is its project, rendered by the
    /// real bundle writer. Returns the pin the mount must come from, and the mount itself.
    fn project_mount(locks: LockPlan) -> (PathBuf, Value) {
        let disk = TempDir::new_in("/var/tmp").expect("disk-backed lab");
        let rootfs = disk.path().join("rootfs");
        fs::create_dir_all(rootfs.join("project")).expect("the image's /project");
        let spec = PodSpec {
            id: "api".to_owned(),
            rootfs,
            workdir: "/project".to_owned(),
            argv: vec!["true".to_owned()],
            inherited_env: Vec::new(),
            env: Vec::new(),
            binds: vec![Bind {
                source: BindSource::Context {
                    project: PathBuf::from("/var/tmp/demo"),
                    rel: PathBuf::from("api"),
                },
                destination: "/project".to_owned(),
                read_only: false,
            }],
            files: Vec::new(),
            identity: None,
        };
        let host = PodHost {
            crun: "/usr/bin/crun".into(),
            resolv_conf: None,
            uid: 1000,
            gid: 1000,
            checkout: Some(disk.path().join("view")),
            locks,
        };
        let bundle = write_bundle(&spec, &host, &disk.path().join("bundle"))
            .expect("render the subfolder pod bundle");
        let config: Value = serde_json::from_slice(&fs::read(&bundle.config).expect("read config"))
            .expect("parse config");
        let mount = config["mounts"]
            .as_array()
            .expect("mounts")
            .iter()
            .find(|mount| mount["destination"] == "/project")
            .cloned()
            .expect("a /project mount");
        (bundle.dir.join("pins/0"), mount)
    }

    fn is_read_only(mount: &Value) -> bool {
        mount["options"]
            .as_array()
            .expect("mount options")
            .iter()
            .any(|option| option == "ro")
    }

    /// A subfolder's `/project` comes from its own pin beneath the locked view, never the view root,
    /// and it stays writable while its folder is free.
    #[test]
    fn a_free_subfolder_project_is_its_pin_and_writable() {
        let (pin, mount) = project_mount(LockPlan::default());
        assert_eq!(mount["source"], json!(pin), "{mount}");
        assert!(!is_read_only(&mount), "{mount}");
    }

    /// A lock on the subfolder makes its `/project` read-only; a lock on another folder does not.
    #[test]
    fn a_locked_subfolder_project_is_read_only() {
        let locked = LockPlan {
            folders: vec!["api".to_owned()],
            ..LockPlan::default()
        };
        let (pin, mount) = project_mount(locked);
        assert_eq!(mount["source"], json!(pin), "{mount}");
        assert!(is_read_only(&mount), "{mount}");

        let other = LockPlan {
            folders: vec!["front".to_owned()],
            ..LockPlan::default()
        };
        let (_, mount) = project_mount(other);
        assert!(!is_read_only(&mount), "{mount}");
    }
}
