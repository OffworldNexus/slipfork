"""The reap decision as one bash script, rendered with shell-quoted parameters.

The script runs on the VM as `bash -c <script>` through the SSH transport, and the same script runs
unchanged against a throwaway tree in the tests (`root` and `owner` are parameters). It reports on
stderr: each fact is one `reap<TAB>...` record, and every other stderr line is progress.
"""

from __future__ import annotations

import shlex

from do_vm.config import REMOTE_USER, STATE_DIR, HarnessError
from do_vm.scratch_names import PROTECTED_NAMES, SCRATCH_PATTERNS

DEFAULT_OLDER_THAN_HOURS = 12

DEFAULT_MAX_ENTRIES = 50

# The bash body. `rec` is the only record channel: every record goes to stderr, tagged `reap`.
_BODY = r"""export LC_ALL=C
cd / || exit 1
rec() { local IFS=$'\t'; printf 'reap\t%s\n' "$*" >&2; }
first_line() { printf '%s\n' "$1" | head -n 1 | tr '\t' ' '; }
command -v findmnt >/dev/null 2>&1 || { echo "slipfork: findmnt is required to check mount points; next: apt install util-linux" >&2; exit 1; }
[ -d "$root" ] || { echo "slipfork: $root is not a directory; next: tools/do_vm.py status" >&2; exit 1; }
root_real=$(realpath -e -- "$root") || exit 1
work=$(mktemp -d /var/tmp/slipfork-reap.XXXXXX) || { echo "slipfork: cannot create a scratch dir under /var/tmp; next: free space in /var/tmp, then re-run" >&2; exit 1; }
trap 'rm -rf -- "$work"' EXIT
now=$(date +%s)
min_age=$((older_hours * 3600))
set -- $(df -B1 --output=size,used,avail -- "$root_real" | tail -n 1)
rec df before "$1" "$2" "$3"

# Prints why a path is unsafe to remove because of a mount: a mount point, a mount below it, or an
# unreadable mount table (fail closed: nothing is removed when the table cannot be read).
mount_clash() {
  _mounts=$(findmnt -rn -o TARGET 2>/dev/null) || { echo "mount table unreadable"; return 0; }
  [ -n "$_mounts" ] || { echo "mount table unreadable"; return 0; }
  while IFS= read -r _m; do
    if [ "$_m" = "$1" ]; then echo "mount point"; return 0; fi
    case "$_m" in "$1"/*) echo "mount below it"; return 0 ;; esac
  done <<EOF
$_mounts
EOF
  return 1
}

# Succeeds when a process has the path as cwd, root, exe or an open fd, or names it on its command
# line or in its environment. This script's own pid and its parent carry the whole script text, so
# both are skipped.
in_use() {
  if command -v fuser >/dev/null 2>&1 && fuser -s "$1" 2>/dev/null; then return 0; fi
  printf '%s\n' "$1" > "$work/pattern"
  [ -f "$work/links" ] || find /proc -mindepth 2 -maxdepth 3 \( -path '/proc/[0-9]*/cwd' -o -path '/proc/[0-9]*/root' -o -path '/proc/[0-9]*/exe' -o -path '/proc/[0-9]*/fd/*' \) -printf '%p %l\n' 2>/dev/null | grep -v -e "^/proc/$$/" -e "^/proc/$PPID/" > "$work/links"
  if grep -qF -f "$work/pattern" "$work/links"; then return 0; fi
  _hits=$(grep -alFsf "$work/pattern" /proc/[0-9]*/cmdline /proc/[0-9]*/environ 2>/dev/null)
  while IFS= read -r _f; do
    [ -n "$_f" ] || continue
    _p=${_f#/proc/}; _p=${_p%%/*}
    case "$_p" in "$$"|"$PPID") continue ;; esac
    return 0
  done <<EOF
$_hits
EOF
  return 1
}

size_of() {
  _sz=$(du -sxb -- "$1" 2>/dev/null | cut -f1)
  echo "${_sz:-0}"
}

# Sets why (empty when the entry is eligible), real, mtime, own, bytes and age for $1; uses $name.
classify() {
  why=""; real=""; mtime=0; own=-; bytes=-1; age=-1
  if [ -L "$1" ]; then why="symlink, never followed"; return 0; fi
  if [ ! -d "$1" ]; then why="not a directory"; return 0; fi
  for _guard in "${protected[@]}"; do
    if [ "$name" = "$_guard" ]; then why="protected name"; return 0; fi
  done
  real=$(realpath -e -- "$1") || { why="cannot resolve"; return 0; }
  case "$real" in "$root_real"/*) ;; *) why="resolves outside ROOT"; return 0 ;; esac
  mtime=$(stat -c %Y -- "$1")
  own=$(stat -c %U -- "$1")
  age=$((now - mtime))
  bytes=$(size_of "$1")
  if [ "$age" -lt "$min_age" ]; then why="too young ($((age / 3600)) h old, needs $older_hours h)"; return 0; fi
  if [ "$own" != "$owner" ]; then why="wrong owner ($own)"; return 0; fi
  if _c=$(mount_clash "$real"); then why="$_c"; return 0; fi
  if in_use "$real"; then why="in use (a process has it open or as its cwd)"; return 0; fi
  return 0
}

# Pass 1: every entry directly under ROOT whose name matches a pattern.
ignored=0
elig=""
echo "[1/3] scanning $root_real" >&2
if ! find "$root_real" -mindepth 1 -maxdepth 1 -print0 > "$work/entries" 2> "$work/find.err"; then
  echo "slipfork: cannot list ROOT; next: sudo ls -la $root_real (fix the unreadable entry or mount), then re-run tools/do_vm.py reap" >&2
  exit 1
fi
while IFS= read -r -d '' path; do
  name=${path##*/}
  match=""
  for i in "${!names[@]}"; do
    if [[ $name =~ ${regexes[$i]} ]]; then match=${names[$i]}; break; fi
  done
  if [ -z "$match" ]; then ignored=$((ignored + 1)); continue; fi
  classify "$path"
  if [ -n "$why" ]; then
    rec row skip "$age" "$bytes" "$own" "$why" "$path"
  else
    elig="${elig}${mtime}"$'\t'"${age}"$'\t'"${bytes}"$'\t'"${own}"$'\t'"${match}"$'\t'"${path}"$'\n'
  fi
done < "$work/entries"

# Pass 2: the cap, oldest eligible entries first.
eligible=$(printf '%s' "$elig" | grep -c . || true)
echo "[2/3] $eligible eligible; at most $max removed, oldest first" >&2
sel=0
would=0
remove=""
sorted=$(printf '%s' "$elig" | sort -t $'\t' -k1,1n)
while IFS=$'\t' read -r _mt age bytes own match path; do
  [ -n "$path" ] || continue
  if [ "$sel" -lt "$max" ]; then
    sel=$((sel + 1))
    would=$((would + bytes))
    remove="${remove}${age}"$'\t'"${bytes}"$'\t'"${own}"$'\t'"${match}"$'\t'"${path}"$'\n'
    rec row remove "$age" "$bytes" "$own" "$match" "$path"
  else
    rec row skip "$age" "$bytes" "$own" "cap reached (--max $max)" "$path"
  fi
done <<EOF
$sorted
EOF

# Removal: re-validate, unseal, delete subvolumes deepest first, then rm one literal path at a time.
# Returns 0 removed, 1 refused (recorded), 2 stop the run (a tool is missing).
remove_entry() {
  _p=$1
  name=${_p##*/}
  rm -f -- "$work/links"
  classify "$_p"
  if [ -n "$why" ]; then rec result failed "$_p" "$why"; return 1; fi
  if [ "$real" != "$root_real/$name" ]; then rec result failed "$_p" "resolves to $real, not $root_real/$name"; return 1; fi
  if [ "$(stat -f -c %T -- "$_p")" != btrfs ] && [ "$(stat -c %d -- "$_p")" != "$(stat -c %d -- "$root_real")" ]; then
    rec result failed "$_p" "on another device than ROOT"; return 1
  fi
  chmod -R u+rwX -- "$_p" 2>/dev/null
  if [ "$(stat -f -c %T -- "$_p")" = btrfs ]; then
    _subvols=""
    while IFS= read -r -d '' _d; do
      if [ "$(stat -c %i -- "$_d")" = 256 ]; then _subvols="${_subvols}${_d}"$'\n'; fi
    done < <(find "$_p" -depth -type d -print0)
    while IFS= read -r _sv; do
      [ -n "$_sv" ] || continue
      if ! command -v btrfs >/dev/null 2>&1; then
        rec result stopped "$_p" "btrfs is not on PATH; next: apt install btrfs-progs"
        return 2
      fi
      if _err=$(btrfs property set -ts "$_sv" ro false 2>&1); then :; else
        rec result failed "$_p" "unlock $_sv: $(first_line "$_err")"; return 1
      fi
      if _err=$(btrfs subvolume delete "$_sv" 2>&1); then :; else
        rec result failed "$_p" "delete $_sv: $(first_line "$_err")"; return 1
      fi
    done <<EOF
$_subvols
EOF
  fi
  chmod -R u+rwX -- "$_p" 2>/dev/null
  if _err=$(rm -rf --one-file-system -- "$_p" 2>&1); then :; else
    rec result failed "$_p" "rm: $(first_line "$_err")"; return 1
  fi
  if [ -e "$_p" ] || [ -L "$_p" ]; then rec result failed "$_p" "still present after rm"; return 1; fi
  rec result removed "$_p" "$2"
  return 0
}

removed=0
freed=0
if [ "$apply" = 1 ]; then
  echo "[3/3] removing $sel" >&2
  n=0
  while IFS=$'\t' read -r _mt bytes _own _match path; do
    [ -n "$path" ] || continue
    n=$((n + 1))
    echo "  [$n/$sel] ${path##*/}" >&2
    _sz=$bytes
    remove_entry "$path" "$_sz"
    case $? in
      0) removed=$((removed + 1)); freed=$((freed + _sz)) ;;
      2) break ;;
    esac
  done <<EOF
$remove
EOF
  set -- $(df -B1 --output=size,used,avail -- "$root_real" | tail -n 1)
  rec df after "$1" "$2" "$3"
  rec summary applied "$removed" "$freed"
else
  echo "[3/3] dry-run: nothing removed" >&2
  rec summary dry-run "$sel" "$would"
fi

if _all=$(findmnt -rn -o TARGET 2>/dev/null) && [ -n "$_all" ]; then
  while IFS= read -r _m; do
    case "$_m" in /mnt/sf-m*|/mnt/m31*) rec other "$_m" ;; esac
  done <<EOF
$_all
EOF
else
  echo "slipfork: mount table unreadable; the /mnt footer is skipped" >&2
fi
rec ignored "$ignored"
exit 0
"""


def _array(name: str, values: tuple[str, ...] | list[str]) -> str:
    return f"{name}=({' '.join(shlex.quote(value) for value in values)})"


def render_reap_script(
    *,
    root: str = STATE_DIR,
    owner: str = REMOTE_USER,
    older_than_hours: int = DEFAULT_OLDER_THAN_HOURS,
    max_entries: int = DEFAULT_MAX_ENTRIES,
    apply: bool = False,
) -> str:
    """The reap script: a parameter header (every value shell-quoted), then the fixed body."""
    if older_than_hours < 0 or max_entries < 0:
        raise HarnessError("--older-than and --max must be zero or more")
    header = "\n".join(
        [
            "set -u",
            f"root={shlex.quote(root)}",
            f"owner={shlex.quote(owner)}",
            f"older_hours={int(older_than_hours)}",
            f"max={int(max_entries)}",
            f"apply={1 if apply else 0}",
            _array("protected", PROTECTED_NAMES),
            _array("names", [pattern.name for pattern in SCRATCH_PATTERNS]),
            _array("regexes", [pattern.regex for pattern in SCRATCH_PATTERNS]),
        ]
    )
    return header + "\n" + _BODY
