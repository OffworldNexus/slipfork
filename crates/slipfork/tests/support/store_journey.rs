//! The store journey: Btrfs folders mounted after the daemon started, and stuck rows that `up` must
//! repair or refuse.
//!
//! One private user and mount namespace (`unshare --user --map-current-user --mount`, so no root and
//! the same uid the pods use) runs the shell journey. The daemon starts first, over plain disk
//! folders, so its start-time mount table has no Btrfs mount. Then this test enters that namespace
//! from a short-lived child (`setns`) and bind-mounts each Btrfs folder over its project folder with
//! `mount(2)`. The CLI then runs in each project. These must hold:
//!
//! - `sa`, a fresh project, boots on its mount's store;
//! - `sb`, a never-live row on the data-home fallback, moves onto its mount's store on the next `up`;
//! - `sc`, a row whose store holds data, refuses with one cause and one `next:`, unchanged;
//! - `se`, a never-live row on a store that is neither the fallback nor Btrfs, refuses unchanged;
//! - `sf`, a never-live row whose checkout moved away, re-homes and adopts the new checkout.
//!
//! The `unshare` child is killed and reaped on every exit path, and the namespace dies with the
//! daemon, so no mount outlives the run. Nothing is mocked.

use std::ffi::CString;
use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::Value;
use slipfork_world::ledger::{ForkLedger, RootRequest, StatePaths};
use slipfork_world::{STORE_DIR, WorldName, is_btrfs_path};

use crate::lab_daemons::LabDaemons;
use crate::live_lab::{self, RunRoot};

/// The project folders, each with its own port: see the module docs for what each one exercises.
const PROJECTS: [&str; 5] = ["sa", "sb", "sc", "se", "sf"];

/// Runs inside the namespace. It starts the daemon, then waits for the test to bind the Btrfs
/// folders (`$OUT/mounted`, bounded to three minutes), then runs the CLI in each folder. Each step
/// writes `<step>.out`, `<step>.err` and `<step>.rc` under `$OUT`, which the Rust side asserts.
const JOURNEY: &str = r#"set -u
cd "$OUT" || exit 3
"$SLIPFORK" gc --dry-run > 1-daemon.out 2> 1-daemon.err; echo $? > 1-daemon.rc
waited=0
while [ ! -e "$OUT/mounted" ]; do
  waited=$((waited + 1))
  if [ "$waited" -gt 3600 ]; then echo "no mount release" > 1-bind.err; exit 4; fi
  sleep 0.05
done
step() {
  name=$1; dir=$2; shift 2
  (cd "$dir" && "$SLIPFORK" "$@" > "$OUT/$name.out" 2> "$OUT/$name.err"; echo $? > "$OUT/$name.rc")
}
step 2-up-sa "$PROJ/sa" up
step 3-up-sb "$PROJ/sb" up
step 4-up-sc "$PROJ/sc" up
step 5-up-se "$PROJ/se" up
step 6-up-sf "$PROJ/sf" up
step 7-doctor-sa "$PROJ/sa" doctor --json
step 8-doctor-sc "$PROJ/sc" doctor --json
step 9-doctor-plain "$PLAIN" doctor --json
step 10-doctor-plain-text "$PLAIN" doctor
"#;

/// The one-service Forkfile every project uses; each project gets its own port.
fn forkfile(port: u16) -> String {
    format!(
        "# forkfile: 0.1\nimage box from python:3.13-slim {{\n  service web {{\n    port {port}\n    route /\n    run: python3 -m http.server {port}\n  }}\n}}\n"
    )
}

/// Stops this journey's daemons and their worlds on every exit path, including a panic.
struct Stop {
    runtime: PathBuf,
    state: PathBuf,
}

impl Drop for Stop {
    fn drop(&mut self) {
        LabDaemons::new(&self.runtime, &self.state).stop();
    }
}

/// The `unshare` child, killed and reaped on every exit path, a panic in this test included.
struct Journey(Option<Child>);

impl Journey {
    fn child(&mut self) -> &mut Child {
        self.0
            .as_mut()
            .expect("the journey child is held until it finishes")
    }

    fn finish(mut self) -> Output {
        self.0
            .take()
            .expect("the journey child is held until it finishes")
            .wait_with_output()
            .expect("the journey finishes")
    }
}

impl Drop for Journey {
    fn drop(&mut self) {
        if let Some(mut child) = self.0.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

/// The ledger writer the seeding uses; it is dropped before the daemon starts.
fn writer(paths: &StatePaths) -> ForkLedger {
    fs::create_dir_all(&paths.state_dir).expect("create the seeded state directory");
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(paths.state_dir.join("daemon.lock"))
        .expect("open the ledger lock");
    ForkLedger::open_writer(paths.clone(), lock).expect("open the seeding writer")
}

/// Seeds one row that never went live, exactly as a root registration leaves it.
fn seed(ledger: &ForkLedger, name: &str, checkout: &Path, store: &Path, now_ms: i64) {
    ledger
        .register_root(RootRequest {
            name: WorldName::parse(name).expect("a valid world name"),
            checkout_path: checkout.to_path_buf(),
            store_root: store.to_path_buf(),
            now_ms,
        })
        .expect("seed the stuck row");
}

/// Bind-mounts `source` over `target` inside the namespace of process `pid`, from a child that has
/// entered that user and mount namespace. `mount(2)` is called directly: `mount(8)` refuses any
/// effective uid but 0, and the namespace keeps this user's own uid for the pods.
fn bind_into(pid: u32, source: &Path, target: &Path) -> io::Result<()> {
    let user = File::open(format!("/proc/{pid}/ns/user"))?;
    let mount = File::open(format!("/proc/{pid}/ns/mnt"))?;
    let source = CString::new(source.as_os_str().as_bytes())?;
    let target = CString::new(target.as_os_str().as_bytes())?;
    let (user_fd, mount_fd) = (user.as_raw_fd(), mount.as_raw_fd());
    let mut helper = Command::new("true");
    // SAFETY: the closure runs in the forked child before `exec`, which is single-threaded. It makes
    // only raw syscalls on descriptors and C strings prepared above, and returns the OS error.
    unsafe {
        helper.pre_exec(move || {
            if libc::setns(user_fd, libc::CLONE_NEWUSER) != 0 {
                return Err(io::Error::last_os_error());
            }
            if libc::setns(mount_fd, libc::CLONE_NEWNS) != 0 {
                return Err(io::Error::last_os_error());
            }
            let bound = libc::mount(
                source.as_ptr(),
                target.as_ptr(),
                std::ptr::null(),
                libc::MS_BIND,
                std::ptr::null(),
            );
            if bound != 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let status = helper.output()?;
    if status.status.success() {
        Ok(())
    } else {
        Err(io::Error::other(
            String::from_utf8_lossy(&status.stderr).into_owned(),
        ))
    }
}

/// Waits until `path` exists, failing closed if the namespace exits first.
fn await_file(path: &Path, journey: &mut Child) {
    let deadline = Instant::now() + Duration::from_secs(180);
    while !path.exists() {
        if let Ok(Some(status)) = journey.try_wait() {
            panic!(
                "the namespace exited ({status}) before `{}` appeared",
                path.display()
            );
        }
        assert!(
            Instant::now() < deadline,
            "fail closed: `{}` never appeared.\nnext: check the daemon log under the run root",
            path.display()
        );
        thread::sleep(Duration::from_millis(100));
    }
}

fn read(dir: &Path, name: &str) -> String {
    fs::read_to_string(dir.join(name)).unwrap_or_default()
}

fn code(dir: &Path, step: &str) -> i32 {
    read(dir, &format!("{step}.rc"))
        .trim()
        .parse()
        .unwrap_or(-1)
}

fn describe(output: &Output) -> String {
    format!(
        "status: {:?}\nstdout: {}\nstderr: {}",
        output.status.code(),
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

/// The one journey: see the module docs.
pub fn run() {
    let suffix = live_lab::unique_suffix();
    let mut btrfs = live_lab::live_run_root("store-mount");
    let disk = RunRoot::create_plain_at(PathBuf::from("/var/tmp"), "slipfork-store-mount");
    assert!(
        !is_btrfs_path(Path::new("/var/tmp")).unwrap_or(true),
        "fail closed: `/var/tmp` is on Btrfs, so the project folders cannot start on plain disk.\nnext: run the lab on a host whose /var/tmp is ext4 or xfs"
    );
    let runtime_base = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/dev/shm/slipfork-live-runtime"));
    let runtime = runtime_base.join(format!("sm-{suffix}"));
    fs::create_dir_all(&runtime).expect("create the isolated runtime directory");
    btrfs.adopt(runtime.clone());

    let src = btrfs.join("src");
    let state = btrfs.join("state");
    let out = btrfs.join("out");
    let proj = disk.join("proj");
    let plain = disk.join("plain").join("sd");
    let data = disk.join("data");
    let home = disk.join("home");
    let old = disk.join("old");
    let store_c = disk.join("store-c");
    let store_e = disk.join("store-e");
    for dir in [&src, &state, &out, &proj, &data, &home, &old, &store_e] {
        fs::create_dir_all(dir).expect("create a journey directory");
    }
    fs::create_dir_all(store_c.join("worlds").join("sc")).expect("create the store with data");
    for (index, name) in PROJECTS.iter().enumerate() {
        let source = src.join(name);
        fs::create_dir_all(&source).expect("create a Btrfs project source");
        let port = 8111 + u16::try_from(index).expect("five projects");
        fs::write(source.join("Forkfile"), forkfile(port)).expect("write the Forkfile");
        fs::create_dir_all(proj.join(name)).expect("create a project mount point");
    }
    fs::create_dir_all(&plain).expect("create the plain folder");

    // Seed while no daemon runs. `sb` and `sf` record the absent data-home fallback, `sc` a store
    // with data, `se` a plain non-Btrfs store with no worlds; `sf`'s checkout never existed here.
    let stamp = (live_lab::nanos() / 1_000_000) as i64;
    let paths = StatePaths::new(state.join("slipfork"));
    let fallback = data.join("slipfork").join("store");
    {
        let ledger = writer(&paths);
        seed(&ledger, "sb", &proj.join("sb"), &fallback, stamp);
        seed(&ledger, "sc", &proj.join("sc"), &store_c, stamp);
        seed(&ledger, "se", &proj.join("se"), &store_e, stamp);
        seed(&ledger, "sf", &old.join("sf"), &fallback, stamp);
    }

    let _stop = Stop {
        runtime: runtime.clone(),
        state: state.clone(),
    };
    let mut journey = Journey(Some(
        Command::new("unshare")
            .args([
                "--user",
                "--map-current-user",
                "--mount",
                "--propagation",
                "private",
                "--",
                "sh",
                "-c",
                JOURNEY,
            ])
            .env("SLIPFORK", env!("CARGO_BIN_EXE_slipfork"))
            .env("OUT", &out)
            .env("SRC", &src)
            .env("PROJ", &proj)
            .env("PLAIN", &plain)
            .env("XDG_RUNTIME_DIR", &runtime)
            .env("XDG_STATE_HOME", &state)
            .env("XDG_DATA_HOME", &data)
            .env("HOME", &home)
            .env("NO_COLOR", "1")
            .env("TERM", "dumb")
            .env_remove("XDG_CONFIG_HOME")
            .current_dir(&out)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap_or_else(|error| {
                panic!(
                    "fail closed: cannot start `unshare` ({error}).\nnext: install util-linux (unshare) and retry"
                )
            }),
    ));

    // The daemon has started (its `gc --dry-run` finished) before any Btrfs folder is mounted.
    await_file(&out.join("1-daemon.rc"), journey.child());
    let pid = journey.child().id();
    for name in PROJECTS {
        bind_into(pid, &src.join(name), &proj.join(name)).unwrap_or_else(|error| {
            panic!(
                "fail closed: cannot bind the Btrfs folder of `{name}` into the journey's namespace: {error}\nnext: enable unprivileged user namespaces (kernel.apparmor_restrict_unprivileged_userns=0) and retry"
            )
        });
    }
    fs::write(out.join("mounted"), b"").expect("release the journey");
    let output = journey.finish();
    assert!(
        output.status.success(),
        "the journey's namespace failed:\n{}",
        describe(&output)
    );

    assert_eq!(
        code(&out, "1-daemon"),
        0,
        "the daemon must start: {}",
        read(&out, "1-daemon.err")
    );

    // `sa`: a fresh project on a Btrfs mount that appeared after the daemon started.
    assert_eq!(
        code(&out, "2-up-sa"),
        0,
        "a Btrfs project whose mount appeared after the daemon started must boot:\n{}{}",
        read(&out, "2-up-sa.out"),
        read(&out, "2-up-sa.err")
    );

    // `sb`: the stuck row moves onto the mount's store on this `up`.
    assert_eq!(
        code(&out, "3-up-sb"),
        0,
        "the stuck row must be re-homed and boot:\n{}{}",
        read(&out, "3-up-sb.out"),
        read(&out, "3-up-sb.err")
    );

    // `sc`: a row whose store holds data refuses with one cause and one remedy, and stays put.
    assert_eq!(code(&out, "4-up-sc"), 1, "a store with data must refuse");
    let refused = read(&out, "4-up-sc.err");
    let cause = format!("`{}` is not on Btrfs", store_c.display());
    assert!(
        refused.contains(&cause),
        "the refusal names the store: {refused}"
    );
    assert_eq!(refused.matches("next:").count(), 1, "one remedy: {refused}");
    assert!(
        store_c.join("worlds").join("sc").is_dir(),
        "the store with data is untouched"
    );

    // `se`: a never-live row on a store that is neither the fallback nor Btrfs is refused as is.
    assert_eq!(
        code(&out, "5-up-se"),
        1,
        "a never-live row on a non-fallback store must refuse: {}",
        read(&out, "5-up-se.err")
    );
    let refused = read(&out, "5-up-se.err");
    let cause = format!("`{}` is not on Btrfs", store_e.display());
    assert!(
        refused.contains(&cause),
        "the refusal names the store: {refused}"
    );
    assert_eq!(refused.matches("next:").count(), 1, "one remedy: {refused}");
    assert!(
        !store_e.join("worlds").exists(),
        "the refused store gains no worlds folder"
    );

    // `sf`: a never-live row whose checkout moved re-homes onto the mount's store and adopts it.
    assert_eq!(
        code(&out, "6-up-sf"),
        0,
        "a never-live row whose checkout moved must re-home and adopt:\n{}{}",
        read(&out, "6-up-sf.out"),
        read(&out, "6-up-sf.err")
    );

    // The doctor from each folder: the project's store verdict, and the off-Btrfs warning.
    let doctor_sa: Value = serde_json::from_str(&read(&out, "7-doctor-sa.out"))
        .expect("doctor --json from sa is JSON");
    assert_eq!(doctor_sa["cwd_ok"], true, "{doctor_sa}");
    assert_eq!(doctor_sa["checks"][0]["ok"], true, "{doctor_sa}");
    let doctor_sc: Value = serde_json::from_str(&read(&out, "8-doctor-sc.out"))
        .expect("doctor --json from sc is JSON");
    assert_eq!(code(&out, "8-doctor-sc"), 1, "{doctor_sc}");
    assert_eq!(doctor_sc["ready"], false, "{doctor_sc}");
    assert_eq!(doctor_sc["checks"][0]["name"], "Storage", "{doctor_sc}");
    assert_eq!(doctor_sc["checks"][0]["ok"], false, "{doctor_sc}");
    assert!(
        doctor_sc["checks"][0]["detail"]
            .as_str()
            .is_some_and(|detail| detail.contains("is not on Btrfs")),
        "{doctor_sc}"
    );
    let doctor_plain: Value = serde_json::from_str(&read(&out, "9-doctor-plain.out"))
        .expect("doctor --json from a plain folder is JSON");
    let storage = &doctor_plain["checks"][0];
    assert_eq!(storage["name"], "Storage", "{doctor_plain}");
    assert_eq!(storage["ok"], true, "{doctor_plain}");
    assert_eq!(storage["warn"], true, "{doctor_plain}");
    assert_eq!(doctor_plain["cwd_ok"], false, "{doctor_plain}");
    // The other rows depend on the host, so the verdict follows them: `⚠ Ready` iff ready.
    let ready = doctor_plain["ready"] == true;
    assert_eq!(
        code(&out, "9-doctor-plain"),
        if ready { 0 } else { 1 },
        "{doctor_plain}"
    );
    let headline = read(&out, "10-doctor-plain-text.out");
    let first = headline.lines().next().unwrap_or_default();
    assert_eq!(
        first.starts_with("⚠ Ready, but not in this folder"),
        ready,
        "{headline}"
    );
    if !ready {
        assert!(first.starts_with("✗ "), "{headline}");
    }

    // The ledger: `sa`, `sb` and `sf` record their mount's store, `sc` and `se` keep theirs, and
    // `sf` is adopted onto its new checkout.
    let rows = ForkLedger::open_reader(paths.state_dir.clone())
        .expect("the ledger reads after the journey")
        .list()
        .expect("the rows read");
    let at = |name: &str| {
        rows.worlds
            .iter()
            .find(|row| row.world_name == name)
            .map(|row| (row.store_root.clone(), row.checkout_path.clone()))
    };
    assert_eq!(
        at("sa"),
        Some((proj.join("sa").join(STORE_DIR), proj.join("sa")))
    );
    assert_eq!(
        at("sb"),
        Some((proj.join("sb").join(STORE_DIR), proj.join("sb")))
    );
    assert_eq!(at("sc"), Some((store_c.clone(), proj.join("sc"))));
    assert_eq!(at("se"), Some((store_e.clone(), proj.join("se"))));
    assert_eq!(
        at("sf"),
        Some((proj.join("sf").join(STORE_DIR), proj.join("sf")))
    );

    // The re-home says so on one note line in the `up` output of `sb` and of `sf`.
    for (step, world) in [("3-up-sb", "sb"), ("6-up-sf", "sf")] {
        let text = format!(
            "{}{}",
            read(&out, &format!("{step}.out")),
            read(&out, &format!("{step}.err"))
        );
        assert!(
            text.contains(&format!("re-homed world `{world}`")),
            "{step} says so on one note line: {text}"
        );
    }
}
