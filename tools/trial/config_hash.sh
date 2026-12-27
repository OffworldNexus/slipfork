#!/usr/bin/env bash
# Trial (#448): one hash over what a batch depends on: the plugin's sources (the tool text), the trial config the
# run uses, the job sets, the project registry and the fixtures, and the phase runner. Prints 12 characters.
set -eu
REPO="$(cd "$(dirname "$0")/../.." && pwd)"
cd "$REPO"
{
  cat packages/opencode-slipfork/src/*.ts
  if [ -n "${SLIPFORK_TRIAL_CONFIG:-}" ]; then cat "$SLIPFORK_TRIAL_CONFIG"; else echo "opencode defaults + plugin entry"; fi
  cat packages/opencode-slipfork/package.json
  cat tools/trial/job_model.py tools/trial/jobs_tune.py tools/trial/jobs_held.py tools/trial/trial_projects.py tools/trial/run_job.py
  find tools/trial/projects -type f -print0 | sort -z | xargs -0 cat
} | sha256sum | cut -c1-12
