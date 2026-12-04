//! A second isolated real-Btrfs lab for the fork journeys, with plain and root-context checkouts.

use super::*;

/// One isolated real-Btrfs scratch world shared by both fork journeys: an owner-shaped checkout,
/// a tmpfs daemon runtime, and an isolated `$XDG_STATE_HOME` (its own SQLite ledger and lock).
/// `plain()` is a checkout without a `Dockerfile` (the `fork` copy path); `root_context()` holds
/// `.git` at the context root, where a `fork` branch switch is a real build-input test.
pub(super) struct ForkLab {
    pub(super) root: PathBuf,
    pub(super) runtime: PathBuf,
    pub(super) store_root: PathBuf,
    pub(super) project: PathBuf,
    pub(super) world: String,
    pub(super) daemons: StopOnDrop,
}

pub(super) const PLAIN_FORKFILE: &str = "# forkfile: 0.1\nimage app from python:3.13-slim {\n  service web {\n    run: python3 -m http.server 8000\n  }\n}\n";

/// The shipped demo builds `api/` and `front/`, so `.git` sits outside their contexts and can
/// never expose this regression. This owner shape builds `image app .` with `COPY . .`.
pub(super) const ROOT_FORKFILE: &str = "# forkfile: 0.1\ndomain main\nimage app . {\n  service web {\n    port 8000\n    run: python3 -m http.server 8000\n  }\n}\n";
pub(super) const ROOT_DOCKERFILE: &str = "FROM python:3.13-slim\nWORKDIR /code\nCOPY . .\n";

impl ForkLab {
    pub(super) fn plain() -> Self {
        Self::with_fixture(
            "plaindemo",
            "plain-fork",
            &[
                ("Forkfile", PLAIN_FORKFILE, None),
                ("marker.txt", "plain checkout\n", None),
                ("run.sh", "#!/bin/sh\necho plain\n", Some(0o755)),
            ],
            "feat-plain",
        )
    }

    pub(super) fn root_context() -> Self {
        // One per-run context byte keeps the cold boot a real build instead of a step-cache hit
        // left by an earlier run of this journey.
        let notes = format!("noise {}\n", unique_suffix());
        Self::with_fixture(
            "rootctx",
            "root-context",
            &[
                ("Forkfile", ROOT_FORKFILE, None),
                ("Dockerfile", ROOT_DOCKERFILE, None),
                ("app/main.py", "print('parent')\n", None),
                ("notes.txt", notes.as_str(), None),
            ],
            "feat",
        )
    }

    /// Fails closed unless the host gives a real Btrfs scratch root and a tmpfs runtime, writes
    /// `files` into a fresh checkout, and commits it with `fork_branch` ready to switch to.
    pub(super) fn with_fixture(
        world: &str,
        prefix: &str,
        files: &[(&str, &str, Option<u32>)],
        fork_branch: &str,
    ) -> Self {
        let Some(test_root) =
            std::env::var_os("SLIPFORK_TEST_ROOT").filter(|root| !root.is_empty())
        else {
            fail_closed(
                "SLIPFORK_TEST_ROOT is unset or empty.\nnext: SLIPFORK_TEST_ROOT=/mnt/slipfork-live make live-test",
            )
        };
        let test_root = PathBuf::from(test_root);
        if let Err(source) = fs::create_dir_all(&test_root) {
            fail_closed(&format!(
                "cannot create `{}`: {source}\nnext: sudo chown -R \"$(id -u):$(id -g)\" {}",
                test_root.display(),
                test_root.display()
            ));
        }
        assert_eq!(
            fs_magic(&test_root),
            BTRFS_SUPER_MAGIC,
            "fail closed: `{}` is not Btrfs.\nnext: SLIPFORK_TEST_ROOT=/mnt/slipfork-live make live-test",
            test_root.display()
        );
        let Some(runtime) = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from) else {
            fail_closed("XDG_RUNTIME_DIR is unset.\nnext: export XDG_RUNTIME_DIR=/run/user/<uid>");
        };
        assert_eq!(
            fs_magic(&runtime),
            TMPFS_MAGIC,
            "fail closed: `{}` is not tmpfs.\nnext: export XDG_RUNTIME_DIR=/run/user/<uid>",
            runtime.display()
        );
        for tool in ["crun", "unshare", "git"] {
            let _ = require_tool(tool);
        }
        require_registry_egress();
        let store_root = mount_store_for(&test_root);
        let name = WorldName::parse(world).expect("valid world");
        let _ = BtrfsEngine::new(StoreLayout::at(&store_root)).drop_world(&name);
        let root = test_root.join(format!("{prefix}-{}", unique_suffix()));
        let project = root.join(world);
        fs::create_dir_all(&project).expect("create the checkout");
        fs::create_dir_all(root.join("state/slipfork")).expect("create the isolated state dir");
        for (relative, body, mode) in files {
            let path = project.join(relative);
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent).expect("create a fixture directory");
            }
            fs::write(&path, body).expect("write a fixture file");
            if let Some(mode) = mode {
                fs::set_permissions(&path, fs::Permissions::from_mode(*mode))
                    .expect("pin a fixture file mode");
            }
        }
        let git = require_tool("git");
        for args in [
            &["init", "-q"][..],
            &["config", "user.email", "test@slipfork.local"][..],
            &["config", "user.name", "Slipfork Test"][..],
            &["add", "-A"][..],
            &["commit", "-q", "-m", "seed"][..],
            &["branch", "-f", fork_branch][..],
        ] {
            let status = Command::new(&git)
                .arg("-C")
                .arg(&project)
                .args(args)
                .status()
                .expect("run git");
            assert!(status.success(), "git {args:?} failed");
        }
        let daemons = StopOnDrop(LabDaemons::new(&runtime, &root.join("state")));
        Self {
            root,
            runtime,
            store_root,
            project,
            world: world.to_owned(),
            daemons,
        }
    }

    pub(super) fn run(&self, args: &[&str]) -> Output {
        self.run_in(&self.project, args)
    }

    pub(super) fn run_in(&self, directory: &Path, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_slipfork"))
            .args(args)
            .current_dir(directory)
            .env("NO_COLOR", "1")
            .env("TERM", "dumb")
            .env("XDG_RUNTIME_DIR", &self.runtime)
            .env("XDG_STATE_HOME", self.root.join("state"))
            .output()
            .expect("run slipfork")
    }

    /// Runs one command inside a live pod through the real `slipfork exec` control path.
    pub(super) fn exec(&self, directory: &Path, target: &str, argv: &[&str]) -> String {
        let mut args = vec!["exec", target, "--"];
        args.extend_from_slice(argv);
        let output = self.run_in(directory, &args);
        assert!(
            output.status.success(),
            "exec {target} {argv:?} failed: {}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).trim().to_owned()
    }

    /// Every NDJSON frame a `--json` verb streamed before its final summary line.
    pub(super) fn frames(&self, output: &Output, label: &str) -> Vec<serde_json::Value> {
        assert!(
            output.status.success(),
            "{label} failed: stdout={}\nstderr={}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout)
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .map(|line| {
                serde_json::from_str(line)
                    .unwrap_or_else(|error| panic!("{label} must emit NDJSON: {error}"))
            })
            .collect()
    }

    pub(super) fn json(&self, output: &Output, label: &str) -> serde_json::Value {
        self.frames(output, label)
            .pop()
            .unwrap_or_else(|| panic!("{label} emitted no JSON"))
    }

    /// Creates `name` in `project`'s repository so a nested `fork` has a branch to switch to.
    pub(super) fn branch(&self, project: &Path, name: &str) {
        let status = Command::new(require_tool("git"))
            .arg("-C")
            .arg(project)
            .args(["branch", "-f", name])
            .status()
            .expect("create the fork branch");
        assert!(status.success(), "git branch {name} failed");
    }

    /// Stops the lab daemon so the ledger writer is released for a raw mutation.
    pub(super) fn shutdown_daemon(&self) {
        if let Ok(mut stream) = UnixStream::connect(self.runtime.join("daemon.sock")) {
            let _ = stream.write_all(b"{\"v\":1,\"id\":\"bye\",\"method\":\"shutdown\"}\n");
            let mut reply = [0_u8; 256];
            let _ = stream.read(&mut reply);
        }
    }

    /// Deletes one root row with a raw single-connection handle, leaving its fork edge dangling.
    pub(super) fn delete_root_row(&self, world_name: &str) {
        let db = self.root.join("state/slipfork/state.db");
        assert!(db.is_file(), "the daemon ledger lives at {}", db.display());
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("test runtime");
        runtime.block_on(async {
            let options = SqliteConnectOptions::new()
                .filename(&db)
                .foreign_keys(false)
                .busy_timeout(Duration::from_secs(5));
            let pool = SqlitePoolOptions::new()
                .max_connections(1)
                .connect_with(options)
                .await
                .expect("open the daemon ledger directly");
            let conn = SqlxSqliteConnector::from_sqlx_sqlite_pool(pool);
            let deleted = conn
                .execute_unprepared(&format!(
                    "DELETE FROM worlds WHERE world_name='{world_name}'"
                ))
                .await
                .expect("delete the root row");
            assert_eq!(
                deleted.rows_affected(),
                1,
                "delete exactly the `{world_name}` root row"
            );
            conn.close().await.expect("close the raw ledger handle");
        });
    }

    /// The daemon's rows through the ordinary offline ledger reader.
    pub(super) fn ledger_rows(&self) -> slipfork_world::LedgerRows {
        ForkLedger::open_reader(self.root.join("state/slipfork"))
            .expect("open the daemon ledger read-only")
            .list()
            .expect("read the daemon ledger rows")
    }

    pub(super) fn node_state(&self, reply: &serde_json::Value, name: &str) -> Option<String> {
        reply["nodes"].as_array()?.iter().find_map(|node| {
            (node["kind"] == "image" && node["name"] == name)
                .then(|| node["state"].as_str().unwrap_or_default().to_owned())
        })
    }

    /// Every NDJSON frame on stdout, success or failure: a refused verb still streams its typed
    /// error object as the final line, and its empty plan proves nothing booted.
    pub(super) fn raw_frames(output: &Output) -> Vec<serde_json::Value> {
        String::from_utf8_lossy(&output.stdout)
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .filter_map(|line| serde_json::from_str(line).ok())
            .collect()
    }

    pub(super) fn stamp(&self, world: &str) -> serde_json::Value {
        serde_json::from_slice(
            &fs::read(
                self.store_root
                    .join(format!("worlds/{world}/.slipfork-world-stamp.json")),
            )
            .unwrap_or_else(|error| panic!("read the `{world}` world stamp: {error}")),
        )
        .unwrap_or_else(|error| panic!("parse the `{world}` world stamp: {error}"))
    }

    /// The sealed read-only rootfs the daemon's `WorldHeads` recorded for the `app` image.
    pub(super) fn image_rootfs(&self, world: &str) -> PathBuf {
        let path = self
            .runtime
            .join("slipfork/heads")
            .join(format!("{world}.json"));
        let heads: serde_json::Value =
            serde_json::from_slice(&fs::read(&path).unwrap_or_else(|error| {
                panic!(
                    "read the `{world}` daemon heads `{}`: {error}",
                    path.display()
                )
            }))
            .unwrap_or_else(|error| panic!("parse the `{world}` daemon heads: {error}"));
        PathBuf::from(
            heads["images"]["app"]["rootfs"]
                .as_str()
                .unwrap_or_else(|| {
                    panic!("the `{world}` heads must record the `app` image rootfs: {heads}")
                }),
        )
    }
}

impl Drop for ForkLab {
    fn drop(&mut self) {
        let _ = self.run(&["down"]);
        self.daemons.0.stop();
        let engine = BtrfsEngine::new(StoreLayout::at(&self.store_root));
        if let Ok(world) = WorldName::parse(&self.world) {
            let _ = engine.drop_world(&world);
        }
        let _ = fs::remove_dir_all(&self.root);
    }
}
