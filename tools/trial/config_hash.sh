#!/usr/bin/env bash
# Trial #361 phase C: one hash over the configuration a run depends on: the plugin sources (which hold
# the context line and the tool descriptions), the permission profile, and the job prompts.
# A run is only counted on the hash it ran under. Prints the 12-character hash.
set -eu
REPO="$(cd "$(dirname "$0")/../.." && pwd)"
cd "$REPO"
{
  cat tools/trial/plugin/src/*.ts
  cat tools/trial/plugin/profiles/trial-361.opencode.jsonc
  cat tools/trial/plugin/package.json
  uv run --no-project python -c 'import json, sys; sys.path.insert(0, "tools/trial"); import run_job; print(json.dumps([[j.number, j.prompt] for j in run_job.JOBS]))'
} | sha256sum | cut -c1-12
