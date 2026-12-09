//! The shipped binary in an isolated root, plus the secret-scan and transcript helpers.

use super::*;
use crate::spawn::{SLIPFORK_HINT, SpawnExplained};

// ---------------------------------------------------------------------------------------------
// The shipped binary in an isolated root.
// ---------------------------------------------------------------------------------------------

pub(super) struct Lab {
    pub(super) project: PathBuf,
    pub(super) home: PathBuf,
    pub(super) config: PathBuf,
    pub(super) state: PathBuf,
    pub(super) data: PathBuf,
    pub(super) runtime: PathBuf,
    pub(super) sealed: Mutex<Vec<PathBuf>>,
    pub(super) references: Mutex<Vec<String>>,
    pub(super) images_root: Mutex<Option<PathBuf>>,
    pub(super) daemons: StopOnDrop,
    /// Declared last: the run directory is reaped after the daemons above stop.
    pub(super) _run: live_lab::RunRoot,
}

impl Lab {
    pub(super) fn new(prefix: &str) -> Self {
        let run = live_run_root(prefix);
        let root = run.to_path_buf();
        let project = root.join("project");
        let home = root.join("home");
        let config = root.join("config");
        let state = root.join("state");
        let data = root.join("data");
        let runtime = root.join("runtime");
        for directory in [&project, &home, &config, &state, &data, &runtime] {
            fs::create_dir_all(directory).expect("create an isolated lab directory");
        }
        let daemons = StopOnDrop(LabDaemons::new(&runtime, &state));
        Self {
            _run: run,
            project,
            home,
            config,
            state,
            data,
            runtime,
            sealed: Mutex::new(Vec::new()),
            references: Mutex::new(Vec::new()),
            images_root: Mutex::new(None),
            daemons,
        }
    }

    /// Remembers one `refs.json` key so Drop destroys exactly this run's sealed image.
    pub(super) fn track_reference(&self, reference: &str) {
        self.references
            .lock()
            .expect("lock the tracked references")
            .push(reference.to_owned());
    }

    /// Remembers one sealed subvolume and the shared images root its siblings live in.
    pub(super) fn track_sealed(&self, rootfs: &Path) {
        if let Some(images_root) = rootfs.parent() {
            *self.images_root.lock().expect("lock the images root") =
                Some(images_root.to_path_buf());
        }
        self.sealed
            .lock()
            .expect("lock the sealed rootfs list")
            .push(rootfs.to_path_buf());
    }
}

impl Drop for Lab {
    fn drop(&mut self) {
        self.daemons.0.stop();
        let images_root = self.images_root.lock().ok().and_then(|slot| slot.clone());
        if let Some(images_root) = images_root
            && let Some(store_root) = images_root.parent()
        {
            let engine = BtrfsEngine::new(StoreLayout::at(store_root));
            let refs: BTreeMap<String, String> = fs::read(images_root.join("refs.json"))
                .ok()
                .and_then(|bytes| serde_json::from_slice(&bytes).ok())
                .unwrap_or_default();
            let layout = ImageLayout::new(images_root.clone());
            let references = self
                .references
                .lock()
                .map(|references| references.clone())
                .unwrap_or_default();
            for reference in references {
                if let Some(digest) = refs.get(&reference) {
                    let _ = engine.destroy(&layout.image(digest), Dirtiness::Dirty, true);
                }
            }
            let sealed = self
                .sealed
                .lock()
                .map(|sealed| sealed.clone())
                .unwrap_or_default();
            for rootfs in sealed {
                let _ = engine.destroy(&rootfs, Dirtiness::Dirty, true);
            }
        }
    }
}

impl Lab {
    pub(super) fn run(&self, args: &[&str], stdin_line: Option<&str>) -> Output {
        let mut command = Command::new(env!("CARGO_BIN_EXE_slipfork"));
        command
            .args(args)
            .current_dir(&self.project)
            .env("NO_COLOR", "1")
            .env("TERM", "dumb")
            .env("HOME", &self.home)
            .env("XDG_CONFIG_HOME", &self.config)
            .env("XDG_STATE_HOME", &self.state)
            .env("XDG_DATA_HOME", &self.data)
            .env("XDG_RUNTIME_DIR", &self.runtime)
            .stdin(if stdin_line.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = command.spawn_explained(SLIPFORK_HINT);
        if let Some(secret) = stdin_line {
            let mut stdin = child.stdin.take().expect("login stdin");
            stdin
                .write_all(format!("{secret}\n").as_bytes())
                .expect("write one password line");
        }
        child.wait_with_output().expect("wait for slipfork")
    }
}

pub(super) fn transcript(output: &Output) -> String {
    let mut text = String::from_utf8_lossy(&output.stdout).into_owned();
    text.push_str(&String::from_utf8_lossy(&output.stderr));
    text
}

pub(super) fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    !needle.is_empty()
        && haystack
            .windows(needle.len())
            .any(|window| window == needle)
}

pub(super) fn assert_no_secret_under(root: &Path, needle: &[u8]) {
    let entries = fs::read_dir(root)
        .unwrap_or_else(|error| panic!("read the sealed rootfs `{}`: {error}", root.display()));
    for entry in entries {
        let path = entry.expect("sealed rootfs entry").path();
        let metadata = fs::symlink_metadata(&path).expect("read rootfs metadata");
        if metadata.file_type().is_symlink() {
            continue;
        }
        if metadata.is_dir() {
            assert_no_secret_under(&path, needle);
        } else if metadata.is_file() {
            let bytes = fs::read(&path).expect("read a sealed rootfs file");
            assert!(
                !contains(&bytes, needle),
                "the registry credential leaked into the built rootfs `{}`",
                path.display()
            );
        }
    }
}
