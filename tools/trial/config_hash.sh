#!/usr/bin/env bash
# Trial #361 phase C: one hash over the configuration a run depends on: the plugin sources (which hold
# the context line and the tool descriptions), the user's trial config (SLIPFORK_TRIAL_CONFIG, if set), and the job prompts.
# A run is only counted on the hash it ran under. Prints the 12-character hash.
set -eu
REPO="$(cd "$(dirname "$0")/../.." && pwd)"
cd "$REPO"
{
  cat packages/opencode-slipfork/src/*.ts
  if [ -n "${SLIPFORK_TRIAL_CONFIG:-}" ]; then cat "$SLIPFORK_TRIAL_CONFIG"; else echo "opencode defaults + plugin entry"; fi
  cat packages/opencode-slipfork/package.json
  uv run --no-project python -c 'import json, sys; sys.path.insert(0, "tools/trial"); import run_job; print(json.dumps([[j.number, j.prompt] for j in run_job.JOBS]))'
} | sha256sum | cut -c1-12
