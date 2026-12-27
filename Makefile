CARGO ?= cargo
UV ?= uv
UVX ?= uvx

# Full logs of test runs (tools/keep_log.py): unfiltered, on disk, never RAM /tmp. CI points KEEP_LOG_DIR at runner.temp.
KEEP_LOG_DIR ?= /var/tmp
KEEP_LOG = $(UV) run --no-project tools/keep_log.py run

# One canonical build dir, honouring a redirected CARGO_TARGET_DIR (CI caches, agent builds).
# The binary always comes from this checkout; only a `make SLIPFORK_BIN=...` command-line
# override wins, never an inherited environment value.
TARGET_DIR ?= $(if $(CARGO_TARGET_DIR),$(CARGO_TARGET_DIR),target)
SLIPFORK_BIN := $(abspath $(TARGET_DIR))/debug/slipfork

# Point this at a directory on a real Btrfs mount (a loop file is fine); never `/tmp`.
SLIPFORK_TEST_ROOT ?=
LIVE_RUNTIME_DIR ?= /dev/shm/sf-live-runtime
# The suites boot the helper this checkout builds, never an installed `/usr/bin` copy.
LIVE_PROFILE ?= debug
LIVE_CARGO_PROFILE := $(if $(filter release,$(LIVE_PROFILE)),--release,)
LIVE_WORLD_INIT ?= $(TARGET_DIR)/$(LIVE_PROFILE)/slipfork-world-init
LIVE_SUITES := \
	slipfork/critical_status_live \
	slipfork-world/critical_btrfs_live \
	slipfork-world/fork_flat_live \
	slipfork-image/critical_oci_live \
	slipfork-image/critical_dockerfile_live \
	slipfork-world/critical_pod_runtime \
	slipfork-world/critical_snapshot_graph \
	slipfork-world/pod_control_lab \
	slipfork-world/pod_run_live \
	slipfork-world/socket_paths_live \
	slipfork/critical_world_journey \
	slipfork/critical_heads_live \
	slipfork/root_adopt_live \
	slipfork/critical_fork_live \
	slipfork/critical_registry_live \
	slipfork/logs_colour_live \
	slipfork/logs_last_live \
	slipfork/project_root_live \
	slipfork/uv_dev_live \
	slipfork/service_props_live \
	slipfork/node_modules_live \
	slipfork/boot_process_slots_live \
	slipfork/setup_lock_live \
	slipfork/failed_deploy_live \
	slipfork-world/world_env_live \
	slipfork/image_rpc \
	slipfork/dead_root_btrfs \
	slipfork/gc_live \
	slipfork/drop_crash_live \
	slipfork/critical_oneoff_live \
	slipfork/cwd_target_live \
	slipfork/context_overlay_live \
	slipfork/image_implicit_live \
	slipfork/oneoff_empty_world_live \
	slipfork/upgrade_handover_live \
	slipfork/converge_orphan_live \
	slipfork/doctor_btrfs_live \
	slipfork/forks_exclude_live \
	slipfork/pg_template_key_live \
	slipfork/run_root_live

# Suites that expect a `from:` image pull: a warm `.slipfork-store` settles it `cached`, so
# `live-test` refuses to start warm unless `LIVE_RESET=1` provisions the cold store. The cold
# suite runs first so CI pulls the cold base image once, before the warm suites. The tutorial
# journey (`node_modules_live`) also starts from an empty store, because its pages build the worlds
# from nothing; `live-test` purges the store right before that binary.
LIVE_COLD_SUITES := slipfork/critical_status_live slipfork/node_modules_live
LIVE_RESET ?=

# One `<package>/<test>` per line: `tools/do_vm.py test` and tools/tests/test_live_suites.py read it.
print-live-suites:
	@printf '%s\n' $(LIVE_SUITES)

.PHONY: fmt clippy test check coverage guard test-tools live-test print-live-suites lsp-assets js-test typecheck packages-check npm-check docs-check docs-serve docs-stop install uninstall

fmt:
	$(CARGO) fmt --all

clippy:
	$(CARGO) clippy --workspace --all-targets -- -D warnings

test:
	$(KEEP_LOG) --log $(KEEP_LOG_DIR)/slipfork-test.log -- $(CARGO) test --workspace --no-fail-fast

# Local line coverage only: this builds and runs the suites that need no `live`
# feature. Rows whose proving story lives in §2/§5/§6 (Btrfs, crun, OSPP live)
# are proven by `make live-test` on a real Btrfs mount; `make coverage` implies
# no `make coverage-live`. Profiles and reports land in `target/cov` (the tool
# sets CARGO_TARGET_DIR); the first instrumented build takes ~20 minutes once.
COVERAGE_TESTS ?= --workspace --tests
COVERAGE_FILES ?= $(shell find crates -path '*/src/*' -name '*.rs' | sort)

coverage:
	$(UV) run --no-project tools/coverage_report.py --tests "$(COVERAGE_TESTS)" --files "$(COVERAGE_FILES)" --live-suites "$(LIVE_SUITES)"

check:
	$(CARGO) fmt --all -- --check
	$(CARGO) clippy --workspace --all-targets -- -D warnings
	$(CARGO) clippy -p slipfork -p slipfork-world -p slipfork-image --all-targets --features slipfork/live,slipfork-world/live,slipfork-image/live -- -D warnings
	$(KEEP_LOG) --log $(KEEP_LOG_DIR)/slipfork-check.log -- $(CARGO) test --workspace --no-fail-fast
	$(CARGO) test -p slipfork -p slipfork-world -p slipfork-image --features slipfork/live,slipfork-world/live,slipfork-image/live --no-run
	bash editors/zed/check.sh
	$(MAKE) packages-check
	$(MAKE) test-tools
	$(MAKE) guard

# The plugin's tests spawn the real binary from this workspace, never a stand-in.
js-test:
	$(CARGO) build --target-dir "$(TARGET_DIR)" -p slipfork
	cd packages/opencode-slipfork && test -d node_modules || bun install --silent
	cd packages/opencode-slipfork && SLIPFORK_BIN="$(SLIPFORK_BIN)" bun test

typecheck:
	cd packages/opencode-slipfork && test -d node_modules || bun install --silent
	cd packages/opencode-slipfork && npx tsc --noEmit

packages-check: typecheck js-test npm-check

# The npm package's metadata against the workspace version. npm.yml packs and proves the tarball.
npm-check:
	$(UV) run --no-project scripts/npm_plugin.py check

guard:
	$(UV) run --no-project tools/guard.py
	$(UV) run --no-project tools/test_plan.py check

test-tools:
	$(UV) run --no-project -m unittest discover -s tools/tests
	bun test ./.opencode/plugins/autopilot

# A strict build treats any warning as a failure; the highlight check then proves
# the built pages carry coloured `forkfile` tokens (the `.mjs` lives under
# `docs/javascripts/` but `exclude_docs` keeps it off the published site); the
# honesty gate last proves every published `slipfork <verb>` exists in `--help`.
FORKFILE_CHECK := docs/javascripts/forkfile-highlight.check.mjs
COPY_CONSOLE_CHECK := docs/javascripts/copy-console.check.mjs
FORKFILE_CHECK_RUN ?= $(shell command -v node 2>/dev/null || command -v bun 2>/dev/null)

docs-check:
	$(UVX) zensical build --strict
	@test -n "$(FORKFILE_CHECK_RUN)" || { echo "docs-check: node or bun is missing; next: install Node.js to run $(FORKFILE_CHECK)" >&2; exit 1; }
	@$(FORKFILE_CHECK_RUN) $(FORKFILE_CHECK) || { echo "docs-check: forkfile highlighting regressed; next: $(FORKFILE_CHECK_RUN) $(FORKFILE_CHECK)" >&2; exit 1; }
	@$(FORKFILE_CHECK_RUN) $(COPY_CONSOLE_CHECK) || { echo "docs-check: console copy regressed; next: $(FORKFILE_CHECK_RUN) $(COPY_CONSOLE_CHECK)" >&2; exit 1; }
	$(UV) run --no-project tools/check_docs_honesty.py

$(SLIPFORK_BIN):
	$(CARGO) build -p slipfork -p slipfork-world --bins

docs-serve: $(SLIPFORK_BIN)
	$(SLIPFORK_BIN) up

docs-stop: $(SLIPFORK_BIN)
	$(SLIPFORK_BIN) down

# Builds the Zed extension's release asset for one target. The name (and the
# archive's top-level directory) must match `asset_for` in editors/zed/src/lib.rs.
LSP_TARGET ?=
lsp-assets:
	@set -eu; \
	target="$(LSP_TARGET)"; \
	if [ -z "$$target" ]; then target=$$(rustc -vV | sed -n 's/^host: //p'); fi; \
	case "$$target" in \
	  x86_64-*-linux-*) platform=linux; arch=x86_64 ;; \
	  aarch64-*-linux-*) platform=linux; arch=aarch64 ;; \
	  x86_64-apple-darwin) platform=darwin; arch=x86_64 ;; \
	  aarch64-apple-darwin) platform=darwin; arch=aarch64 ;; \
	  x86_64-*-windows-*) platform=windows; arch=x86_64 ;; \
	  aarch64-*-windows-*) platform=windows; arch=aarch64 ;; \
	  *) echo "lsp-assets: no release asset for $$target; next: pass TARGET=<linux|darwin|windows triple> on x86_64 or aarch64" >&2; exit 2 ;; \
	esac; \
	name="slipfork-lsp-$$platform-$$arch"; \
	$(CARGO) build -p slipfork-lsp --bin slipfork-lsp --release --target "$$target"; \
	stage="dist/$$name"; \
	rm -rf "$$stage"; \
	mkdir -p "$$stage"; \
	if [ "$$platform" = windows ]; then \
	  cp "target/$$target/release/slipfork-lsp.exe" "$$stage/slipfork-lsp.exe"; \
	else \
	  cp "target/$$target/release/slipfork-lsp" "$$stage/slipfork-lsp"; \
	fi; \
	if [ -f LICENSE ]; then \
	  cp LICENSE "$$stage/LICENSE"; \
	else \
	  printf 'Slipfork is distributed under the terms published with the source at\nhttps://github.com/OffworldNexus/slipfork\n' > "$$stage/LICENSE"; \
	fi; \
	if [ "$$platform" = windows ]; then \
	  command -v zip >/dev/null 2>&1 || { echo "lsp-assets: zip is missing; next: install zip to build the Windows archive" >&2; exit 2; }; \
	  ( cd dist && zip -qr "$$name.zip" "$$name" ); \
	  echo "dist/$$name.zip"; \
	else \
	  tar -czf "dist/$$name.tar.gz" -C dist "$$name"; \
	  echo "dist/$$name.tar.gz"; \
	fi

live-test:
	@test -n "$(SLIPFORK_TEST_ROOT)" || { \
		echo "live-test: SLIPFORK_TEST_ROOT is unset; next: SLIPFORK_TEST_ROOT=/mnt/slipfork-live make live-test" >&2; exit 2; }
	@case "$(SLIPFORK_TEST_ROOT)" in /|/home|/home/*|/root|/root/*|/etc|/etc/*|/usr|/usr/*|"$$HOME") \
		echo "live-test: refusing $(SLIPFORK_TEST_ROOT) as SLIPFORK_TEST_ROOT; next: SLIPFORK_TEST_ROOT=/mnt/slipfork-live make live-test" >&2; exit 2 ;; esac
	@root=$$(readlink -f "$(SLIPFORK_TEST_ROOT)"); \
	test "$$(stat -f -c %t "$$root" 2>/dev/null)" = 9123683e || { \
		echo "live-test: $$root is not on Btrfs" >&2; \
		echo "next: sudo mkdir -p $$root && sudo truncate -s 12G $$root.img && sudo mkfs.btrfs -f $$root.img && sudo mount -o loop,user_subvol_rm_allowed,noatime $$root.img $$root" >&2; exit 2; }; \
	mnt=$$(findmnt -n -o TARGET -T "$$root" 2>/dev/null); \
	[ -n "$$mnt" ] || mnt=$$(stat -c %m "$$root" 2>/dev/null); \
	[ "$$mnt" = "$$root" ] || { \
		echo "live-test: $$root must be the Btrfs mount root, because a subdirectory shares the parent store; next: SLIPFORK_TEST_ROOT=/mnt/slipfork-live make live-test" >&2; exit 2; }
	@test "$$(stat -f -c %t /dev/shm 2>/dev/null)" = 1021994 || { \
		echo "live-test: /dev/shm is not tmpfs; next: mount a tmpfs to hold XDG_RUNTIME_DIR" >&2; exit 2; }
	@command -v crun >/dev/null 2>&1 || { \
		echo "live-test: crun is missing; next: sudo apt-get install crun" >&2; exit 2; }
	@root=$$(readlink -f "$(SLIPFORK_TEST_ROOT)"); store="$$root/.slipfork-store"; \
	cold=""; for suite in $(LIVE_SUITES); do case " $(LIVE_COLD_SUITES) " in *" $$suite "*) cold="$$cold $$suite";; esac; done; \
	if [ -d "$$store/images" ] && [ -n "$$(ls -A "$$store/images" 2>/dev/null)" ] && [ -n "$$cold" ] && [ "$(LIVE_RESET)" != 1 ]; then \
		echo "live-test: $$store already holds a warm image cache; next: LIVE_RESET=1 make live-test (cold suites:$$cold)" >&2; exit 2; fi; \
	if [ "$(LIVE_RESET)" = 1 ]; then \
		sh "$(abspath scripts/purge-store.sh)" "$$store" || { \
			echo "live-test: cannot delete the warm store $$store; next: stop stale slipfork daemons (pkill -f \"slipfork __daemon\") and retry" >&2; \
			exit 2; }; \
		echo "live-test: cold store $$store"; fi
	@root=$$(readlink -f "$(SLIPFORK_TEST_ROOT)"); \
	rm -rf "$$root/.live"; install -d -m 700 "$$root" "$$root/.live" "$$root/.live/home" "$$root/.live/tmp" || { echo "live-test: cannot create $$root/.live/home; next: sudo chown \"$$(id -u):$$(id -g)\" $$root" >&2; exit 2; }; \
	chmod 700 "$$root/.live/home" "$$root/.live/tmp"; \
	rm -rf "$(LIVE_RUNTIME_DIR)" && install -d -m 700 "$(LIVE_RUNTIME_DIR)"; \
	reaped=0; victims=""; \
	proc_alive() { s=$$(sed 's/^.*) //' "/proc/$$1/stat" 2>/dev/null | cut -c1); [ -n "$$s" ] && [ "$$s" != Z ]; }; \
	for envf in /proc/[0-9]*/environ; do \
		[ -r "$$envf" ] || continue; \
		tr '\0' '\n' 2>/dev/null < "$$envf" | grep -Eq "^XDG_RUNTIME_DIR=($(LIVE_RUNTIME_DIR)|$$root)/" || continue; \
		pid=$${envf#/proc/}; pid=$${pid%/environ}; \
		cmd=$$(tr '\0' ' ' < "/proc/$$pid/cmdline" 2>/dev/null) || continue; \
		case "$$cmd " in /usr/bin/slipfork\ *|/usr/local/bin/slipfork\ *) continue ;; esac; \
		case " $$cmd " in \
			*" __daemon "*|*" __supervise "*|*" slipfork-world-init "*) ;; \
			*) continue ;; \
		esac; \
		victims="$$victims $$pid"; \
	done; \
	for pid in $$victims; do kill -TERM "$$pid" 2>/dev/null && reaped=$$((reaped + 1)); done; \
	i=0; while [ "$$i" -lt 20 ]; do alive=""; for pid in $$victims; do proc_alive "$$pid" && alive=1; done; [ -z "$$alive" ] && break; sleep 0.1; i=$$((i + 1)); done; \
	for pid in $$victims; do proc_alive "$$pid" && kill -9 "$$pid" 2>/dev/null; done; \
	[ "$$reaped" -eq 0 ] || printf 'live-test: reaped %s stale slipfork process(es) from a previous run\n' "$$reaped"
	@case "$(LIVE_PROFILE)" in debug|release) ;; *) \
		echo "live-test: unknown LIVE_PROFILE=$(LIVE_PROFILE); next: LIVE_PROFILE=debug make live-test" >&2; exit 2 ;; esac
	@$(CARGO) build $(LIVE_CARGO_PROFILE) --target-dir "$(TARGET_DIR)" -p slipfork-world --bin slipfork-world-init
	@test -x "$(LIVE_WORLD_INIT)" || { \
		echo "live-test: $(LIVE_WORLD_INIT) is missing; next: $(CARGO) build $(LIVE_CARGO_PROFILE) --target-dir \"$(TARGET_DIR)\" -p slipfork-world --bin slipfork-world-init" >&2; exit 2; }
	@# Each suite gets the shortest possible numbered runtime slot (1…16) because pod control.sock
	@# paths sit close to the 108-byte sun_path limit; the reap above clears a crashed run's __daemon.
	@root=$$(readlink -f "$(SLIPFORK_TEST_ROOT)"); \
	live_cargo_home="$${CARGO_HOME:-$$HOME/.cargo}"; log="$(KEEP_LOG_DIR)/live-test.log"; rm -f "$$log"; \
	live_rustup_home="$${RUSTUP_HOME:-$$HOME/.rustup}"; \
	passed=0; failed=0; total=0; \
	store="$$root/.slipfork-store"; \
	purge_store() { \
		sh "$(abspath scripts/purge-store.sh)" "$$store" || { \
			echo "live-test: cannot purge the warm store $$store before $$suite; next: stop stale slipfork daemons (pkill -f \"slipfork __daemon\") and retry" >&2; \
			exit 2; }; \
		echo "live-test: cold store $$store (before $$suite)"; \
	}; \
	for suite in $(LIVE_SUITES); do \
		pkg=$${suite%%/*}; test=$${suite##*/}; total=$$((total + 1)); \
		slot=$$total; \
		case " $(LIVE_COLD_SUITES) " in *" $$suite "*) purge_store;; esac; \
		install -d -m 700 "$(LIVE_RUNTIME_DIR)/$$slot"; \
		printf '[live] RUN %s %s\n' "$$pkg" "$$test"; \
		$(KEEP_LOG) --no-retry --log "$$log" -- env HOME="$$root/.live/home" TMPDIR="$$root/.live/tmp" \
			CARGO_HOME="$$live_cargo_home" RUSTUP_HOME="$$live_rustup_home" \
			XDG_RUNTIME_DIR="$(LIVE_RUNTIME_DIR)/$$slot" SLIPFORK_TEST_ROOT="$$root" \
			SLIPFORK_WORLD_INIT="$(abspath $(LIVE_WORLD_INIT))" \
			$(CARGO) test $(LIVE_CARGO_PROFILE) --target-dir "$(TARGET_DIR)" -p "$$pkg" --features "$$pkg/live" --test "$$test" -- --test-threads=1; \
		rc=$$?; \
		if [ "$$rc" -eq 0 ]; then \
			passed=$$((passed + 1)); printf '[live] PASS %s %s\n' "$$pkg" "$$test"; \
		else \
			failed=$$((failed + 1)); printf '[live] FAIL %s %s (exit %s)\n' "$$pkg" "$$test" "$$rc"; \
		fi; \
	done; \
	if [ "$$failed" -ne 0 ]; then echo "live-test: FAILED $$passed/$$total — see the FAIL lines above" >&2; echo "live-test: full log $$log (every suite's output, unfiltered)" >&2; exit 1; fi; \
	echo "live-test: $$passed/$$total suites passed"

# ---------------------------------------------------------------------------
# Development installs: a branch build into your own prefix, never /usr.
# ---------------------------------------------------------------------------
PREFIX ?= $(HOME)/.local
BINDIR ?= $(PREFIX)/bin
DEV_BINS := slipfork slipfork-lsp slipfork-world-init

# The package and `install.sh --user` own the well-known bins: refuse /usr, /bin and /sbin,
# and never clobber a binary this Makefile did not put there (receipt: .slipfork-dev-install).
SYSTEM_BINS := /usr|/usr/|/usr/*|/bin|/bin/|/bin/*|/sbin|/sbin/|/sbin/*
RECEIPT := .slipfork-dev-install

install:
	@set -eu; \
	case "$(BINDIR)" in \
	  "") echo "install: refusing an empty BINDIR; next: install the package, or set PREFIX=/some/user/dir make install" >&2; exit 2 ;; \
	  $(SYSTEM_BINS)) echo "install: refusing $(BINDIR); next: install the package, or set PREFIX=/some/user/dir make install" >&2; exit 2 ;; esac; \
	if [ ! -f "$(BINDIR)/$(RECEIPT)" ]; then \
	  for bin in $(DEV_BINS); do \
	    if [ -e "$(BINDIR)/$$bin" ] || [ -L "$(BINDIR)/$$bin" ]; then \
	      echo "install: $(BINDIR)/$$bin exists and was not installed by make; next: remove it or set PREFIX=$$HOME/.local/opt/slipfork make install" >&2; exit 2; \
	    fi; \
	  done; \
	fi; \
	$(CARGO) build --release --target-dir "$(TARGET_DIR)" -p slipfork --bin slipfork; \
	$(CARGO) build --release --target-dir "$(TARGET_DIR)" -p slipfork-lsp --bin slipfork-lsp; \
	$(CARGO) build --release --target-dir "$(TARGET_DIR)" -p slipfork-world --bin slipfork-world-init; \
	install -d -m 0755 "$(BINDIR)"; \
	for bin in $(DEV_BINS); do install -m 0755 "$(TARGET_DIR)/release/$$bin" "$(BINDIR)/$$bin"; done; \
	( cd "$(BINDIR)" && sha256sum $(DEV_BINS) > "$(RECEIPT)" ); \
	echo "installed $(DEV_BINS) -> $(BINDIR); next: put $(BINDIR) before /usr/bin in PATH, then run hash -r"; \
	dev_exe="$(BINDIR)/slipfork"; \
	unit_state=""; \
	if command -v systemctl >/dev/null 2>&1; then \
	  unit_state=$$(systemctl --user show -p LoadState --value slipfork 2>/dev/null || true); \
	fi; \
	if [ "$$unit_state" = loaded ] && systemctl --user is-active --quiet slipfork 2>/dev/null; then \
	  running=$$(systemctl --user show -p ExecStart --value slipfork 2>/dev/null | grep -o 'path=[^ ;]*' | head -n 1 | cut -d= -f2); \
	  if [ -z "$$running" ]; then \
	    pid=$$(systemctl --user show -p MainPID --value slipfork 2>/dev/null || true); \
	    case "$$pid" in ''|0) pid="" ;; esac; \
	    [ -z "$$pid" ] || running=$$(readlink -f "/proc/$$pid/exe" 2>/dev/null || true); \
	  fi; \
	  same=""; \
	  if [ -n "$$running" ]; then \
	    [ "$$(readlink -f "$$running" 2>/dev/null || echo "$$running")" != "$$(readlink -f "$$dev_exe" 2>/dev/null || echo "$$dev_exe")" ] || same=1; \
	  fi; \
	  if [ -z "$$running" ]; then \
	    echo "slipfork: packaged slipfork.service is still active; next: systemctl --user stop slipfork" >&2; \
	  elif [ -z "$$same" ]; then \
	    if systemctl --user stop slipfork >/dev/null 2>&1; then \
	      echo "✓ stopped the packaged slipfork.service — the dev CLI will start the dev daemon"; \
	    else \
	      echo "slipfork: packaged slipfork.service is still active; next: systemctl --user stop slipfork" >&2; \
	    fi; \
	  fi; \
	fi

# Removes exactly the three binaries it installed, proven by the receipt; never systemd units,
# the store, or a binary from the package / `install.sh`.
uninstall:
	@set -eu; \
	case "$(BINDIR)" in \
	  "") echo "uninstall: refusing an empty BINDIR; next: remove the package, or set PREFIX=/some/user/dir make uninstall" >&2; exit 2 ;; \
	  $(SYSTEM_BINS)) echo "uninstall: refusing $(BINDIR); next: remove the package, or set PREFIX=/some/user/dir make uninstall" >&2; exit 2 ;; esac; \
	receipt="$(BINDIR)/$(RECEIPT)"; \
	[ -f "$$receipt" ] || { echo "uninstall: no make install receipt in $(BINDIR); next: remove those files yourself, or use the installer's --uninstall" >&2; exit 2; }; \
	( cd "$(BINDIR)" && sha256sum -c --quiet "$(RECEIPT)" >/dev/null 2>&1 ) || { echo "uninstall: $(BINDIR) no longer holds the make-installed binaries; next: remove them yourself, or use the installer's --uninstall" >&2; exit 2; }; \
	for bin in $(DEV_BINS); do rm -f "$(BINDIR)/$$bin"; done; \
	rm -f "$$receipt"; \
	echo "removed $(DEV_BINS) from $(BINDIR)"; \
	unit_state=""; \
	if command -v systemctl >/dev/null 2>&1; then \
	  unit_state=$$(systemctl --user show -p LoadState --value slipfork 2>/dev/null || true); \
	fi; \
	if [ "$$unit_state" = loaded ] && ! systemctl --user is-active --quiet slipfork 2>/dev/null \
	  && systemctl --user start slipfork >/dev/null 2>&1; then \
	  echo "✓ restarted the packaged slipfork.service"; \
	fi

# ---------------------------------------------------------------------------
# Distribution artifacts (specs/06-distribution-and-docs.md §1-§8).
# ---------------------------------------------------------------------------
VERSION ?= 0.2.0
# `CHANNEL=nightly` needs the run, UTC date and commit that produced the build;
# `scripts/release_stamp.py` turns them into the per-ecosystem stamps below.
CHANNEL ?= stable
STAMP_DATE ?= $(shell date -u +%Y%m%d)
STAMP_RUN ?= 0
STAMP_SHA ?= $(shell git rev-parse --short=7 HEAD 2>/dev/null || true)
PACKAGES_OUT ?= dist/packages
PACKAGES_BUNDLE ?= target/package-bundle
PACKAGES_MUSL_BUNDLE ?= target/package-bundle-musl
MUSL_TARGET ?= $(shell uname -m)-unknown-linux-musl
MUSL_IMAGE ?= rust:alpine

# One gnu bundle, compiled on glibc 2.34, so Rocky 9 (glibc 2.34) installs it.
# A host newer than the floor builds the gnu bundle in `rockylinux:9`; the same
# `--max-glibc` ceiling is then what the builders stamp into Depends/Requires.
# `HOST_GLIBC` is empty on a non-glibc host (musl, BSD), which means a host build
# and no ceiling: set `GNU_CONTAINER=rockylinux:9` explicitly there.
HOST_GLIBC := $(shell ldd --version 2>/dev/null | sed -n '1s/^ldd .*[^0-9]\([0-9][0-9]*\.[0-9][0-9]*\)$$/\1/p')
GNU_CONTAINER ?= $(shell v=$(HOST_GLIBC); [ -n "$$v" ] && [ "$$v" != 2.34 ] && [ "$$(printf '2.34\n%s\n' "$$v" | sort -V | tail -n1)" = "$$v" ] && echo rockylinux:9)
GNU_MAX_GLIBC ?= 2_34
GNU_TARGET_DIR ?= target/package-gnu-target
GNU_CARGO_HOME ?= target/package-cargo-home
GNU_BUNDLE := --max-glibc $(GNU_MAX_GLIBC) \
	$(if $(strip $(GNU_CONTAINER)),--container $(GNU_CONTAINER) --target-dir $(GNU_TARGET_DIR) --cargo-home $(GNU_CARGO_HOME))

.PHONY: packages packages-test packages-bundle packages-probe

# Every artifact must be non-empty and parse as its own format. A truncated
# download or a half-written package fails here, not at install time.
packages-probe:
	@set -e; \
	[ -s $(PACKAGES_OUT)/SHA256SUMS ] || { echo "error: $(PACKAGES_OUT)/SHA256SUMS is missing; next: run make packages" >&2; exit 1; }; \
	for f in $(PACKAGES_OUT)/*.deb; do [ -s "$$f" ] || { echo "error: missing or empty $$f; next: run make packages" >&2; exit 1; }; dpkg-deb -I "$$f" >/dev/null || { echo "error: $$f is not a valid .deb; next: re-run make packages" >&2; exit 1; }; done; \
	for f in $(PACKAGES_OUT)/*.rpm; do [ -s "$$f" ] || { echo "error: missing or empty $$f; next: run make packages" >&2; exit 1; }; if command -v rpm >/dev/null 2>&1; then rpm -qpl "$$f" >/dev/null || { echo "error: $$f is not a valid .rpm" >&2; exit 1; }; else docker run --rm -v "$(PWD)/$(PACKAGES_OUT)":/pkg:ro rockylinux:9 rpm -qpl "/pkg/$$(basename "$$f")" >/dev/null || { echo "error: $$f is not a valid .rpm" >&2; exit 1; }; fi; done; \
	for f in $(PACKAGES_OUT)/*.pkg.tar.zst; do [ -s "$$f" ] || { echo "error: missing or empty $$f; next: run make packages" >&2; exit 1; }; tar --zstd -tf "$$f" >/dev/null || { echo "error: $$f is not a valid pacman package" >&2; exit 1; }; done; \
	for f in $(PACKAGES_OUT)/*.apk $(PACKAGES_OUT)/*.tar.gz; do [ -s "$$f" ] || { echo "error: missing or empty $$f; next: run make packages" >&2; exit 1; }; tar -tzf "$$f" >/dev/null || { echo "error: $$f is not a valid gzip archive" >&2; exit 1; }; done; \
	printf "artifacts in %s:\n" "$(PACKAGES_OUT)"; ls -1 $(PACKAGES_OUT)

packages-bundle:
	scripts/build-bundle.sh --out $(PACKAGES_BUNDLE) $(GNU_BUNDLE)

# Real host-arch artifacts from one measured bundle. rpm and apk use a container
# only because this host has neither rpmbuild nor abuild; the musl bundle is
# compiled in Alpine because the host has no musl toolchain. The gnu bundle is
# compiled on glibc 2.34 (rockylinux:9 when the host is newer), and the builders
# stamp that ceiling into Depends/Requires.
packages:
	@set -eu; \
	stamps="$$($(UV) run --no-project scripts/release_stamp.py env --base '$(VERSION)' --channel '$(CHANNEL)' --date '$(STAMP_DATE)' --run '$(STAMP_RUN)' --sha '$(STAMP_SHA)')" || exit 1; \
	eval "$$stamps"; \
	rm -rf $(PACKAGES_OUT) && mkdir -p $(PACKAGES_OUT); \
	scripts/build-bundle.sh --out $(PACKAGES_BUNDLE) $(GNU_BUNDLE); \
	scripts/build-deb.sh --version "$$DEB_VERSION" --bundle $(PACKAGES_BUNDLE) --max-glibc $(GNU_MAX_GLIBC) --out $(PACKAGES_OUT); \
	scripts/build-rpm.sh --version "$$RPM_VERSION" --release "$$RPM_RELEASE" --bundle $(PACKAGES_BUNDLE) --max-glibc $(GNU_MAX_GLIBC) --out $(PACKAGES_OUT); \
	scripts/build-arch.sh --version "$$ARCH_VERSION" --release "$$ARCH_PKGREL" --bundle $(PACKAGES_BUNDLE) --max-glibc $(GNU_MAX_GLIBC) --out $(PACKAGES_OUT); \
	scripts/build-standalone.sh --bundle $(PACKAGES_BUNDLE) --out $(PACKAGES_OUT); \
	scripts/build-bundle.sh --out $(PACKAGES_MUSL_BUNDLE) --target $(MUSL_TARGET) --max-glibc auto --container $(MUSL_IMAGE); \
	scripts/build-apk.sh --version "$$APK_VERSION" --pkgrel "$$APK_PKGREL" --bundle $(PACKAGES_MUSL_BUNDLE) --out $(PACKAGES_OUT); \
	scripts/build-standalone.sh --bundle $(PACKAGES_MUSL_BUNDLE) --out $(PACKAGES_OUT); \
	( cd $(PACKAGES_OUT) && sha256sum *.deb *.rpm *.pkg.tar.zst *.apk *.tar.gz *.tar.gz.sha256 > SHA256SUMS ); \
	$(MAKE) --no-print-directory packages-probe

# Fast, no-container checks: layout, portable ELF, shell syntax, the release
# stamp grammar, and a real file:// install into a throwaway prefix.
packages-test: packages-bundle
	scripts/check-bundle-layout.sh $(PACKAGES_BUNDLE)
	bash -n scripts/*.sh docs/install.sh
	dash -n docs/install.sh
	$(UV) run --no-project scripts/release_stamp.py self-test
	scripts/check-install.sh --bundle $(PACKAGES_BUNDLE)
	$(MAKE) --no-print-directory packages-probe
