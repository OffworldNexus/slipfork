#!/usr/bin/env bash
# Trial #361 phase C: one gate hold carries one batch. One sync at the start, then the listed runs in
# order. Before anything else it checks the host server answers. No run starts once the hold is past
# CAP seconds. Run inside vm_batch.py with the branch budget (SLIPFORK_VM_BUDGET_MINUTES=90):
#   SLIPFORK_VM_BUDGET_MINUTES=90 uv run --no-project tools/trial/vm_batch.py --label c-batch-1 -- \
#       bash tools/trial/phase_c.sh 540 job:claude-agent/haiku:c-hj1-r1 ...
set -u
CAP="${1:?cap in seconds}"
shift
REPO="$(cd "$(dirname "$0")/../.." && pwd)"
OUT=/var/tmp/slipfork-sandbox-trial/phase-c
mkdir -p "$OUT"
START=$(date +%s)
TAG="$(echo "${1:-batch}" | cut -d: -f3)"
export SLIPFORK_VM_GATE_HELD=1
HEALTH=$(curl -s -m 8 -o /dev/null -w '%{http_code}' "${SLIPFORK_TRIAL_SERVER:?set SLIPFORK_TRIAL_SERVER}/global/health")
echo "server health=$HEALTH"
if [ "$HEALTH" != "200" ]; then
  echo "server does not answer: no run started"
  exit 3
fi
echo "config hash=$(cd "$REPO" && bash tools/trial/config_hash.sh)"
(cd "$REPO" && tools/do_vm.py sync) > "$OUT/$TAG-sync.txt" 2>&1
echo "sync rc=$? at=$(( $(date +%s) - START ))s"
for spec in "$@"; do
  if [ $(( $(date +%s) - START )) -gt "$CAP" ]; then
    echo "cap: not started: $spec"
    continue
  fi
  IFS=: read -r job model label <<< "$spec"
  (cd "$REPO" && uv run --no-project tools/trial/run_job.py --job "$job" --model "$model" --label "$label") > "$OUT/$label.out" 2>&1
  echo "$label rc=$? at=$(( $(date +%s) - START ))s"
done
echo "hold seconds=$(( $(date +%s) - START ))"
