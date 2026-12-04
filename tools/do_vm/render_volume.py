"""Bash renderers for the Btrfs volume: discovery, teardown, signature."""

from __future__ import annotations

from do_vm.config import ProvisionConfig, PROVISION


def render_volume_discovery(config: ProvisionConfig = PROVISION) -> str:
    """Select the one attached volume *disk*, ignoring its `-partN` partition symlinks."""
    return f"""\
volume_device=""
for _attempt in $(seq 1 {config.device_wait_attempts}); do
  _candidates=""
  for _candidate in {config.volume_glob}; do
    case "$_candidate" in
      *-part[0-9]*) continue ;;
    esac
    if [ -e "$_candidate" ]; then
      _candidates="$_candidates $_candidate"
    fi
  done
  set -- $_candidates
  if [ "$#" -eq 1 ]; then
    volume_device="$1"
    break
  fi
  sleep {config.device_wait_seconds}
done
if [ -z "$volume_device" ]; then
  _found=""
  for _candidate in {config.volume_glob}; do
    if [ -e "$_candidate" ]; then
      _found="$_found $_candidate"
    fi
  done
  echo "slipfork: expected exactly one attached DO volume disk ({config.volume_glob}, partitions excluded), found:${{_found:- none}}" >&2
  exit 1
fi
"""


def render_automount_teardown(config: ProvisionConfig = PROVISION) -> str:
    """Stop and delete DigitalOcean's optional "Automatically Format & Mount" wiring."""
    unit_removals = "\n".join(
        f"rm -f {directory}/mnt-volume_*.mount" for directory in config.unit_dirs
    )
    return f"""\
_units_err=$(mktemp)
if _units_raw=$(systemctl list-units --all --plain --no-legend 'mnt-volume_*.mount' 2>"$_units_err"); then
  _units=$(printf '%s\n' "$_units_raw" | awk '{{print $1}}')
  for _unit in $_units; do
    case "$_unit" in
      *.mount) systemctl disable --now "$_unit" ;;
    esac
  done
else
  _units_rc=$?
  echo "slipfork: systemctl list-units failed (rc $_units_rc); cannot prove no DigitalOcean automount unit exists: $(cat "$_units_err")" >&2
  rm -f "$_units_err"
  exit 1
fi
rm -f "$_units_err"
if _targets=$(findmnt -rn -S "$volume_device" -o TARGET); then
  for _target in $_targets; do
    case "$_target" in
      /mnt/*) umount "$_target" ;;
    esac
  done
fi
rm -f {config.udev_rule}
udevadm control --reload-rules
{unit_removals}
systemctl daemon-reload
if [ -f {config.fstab} ]; then
  _volume_name=$(basename "$volume_device")
  awk -v dev="$volume_device" -v name="$_volume_name" '
    $2 ~ /^\\/mnt\\// && ($1 == dev || index($1, name) > 0) {{ next }}
    {{ print }}
  ' {config.fstab} > {config.fstab}.slipfork
  mv {config.fstab}.slipfork {config.fstab}
fi
"""


def render_volume_signature_step(config: ProvisionConfig = PROVISION) -> str:
    """Branch on `blkid`'s exit status; only a proven-empty device is formatted.

    A blank device is formatted only when this invocation created the volume or the operator
    passed `--format-blank`. The emptiness proof reads 8 MiB, because a filesystem can keep label copies at
    0..4 MiB and a 1 MiB probe was proven to miss one. A detected foreign filesystem always
    fails closed, flag or not.
    """
    format_allowed = 1 if config.allow_format else 0
    return f"""\
_format_allowed={format_allowed}
_blkid_err=$(mktemp)
if _type=$(blkid -p -s TYPE -o value "$volume_device" 2>"$_blkid_err"); then
  _type_rc=0
else
  _type_rc=$?
fi
_type_err=$(cat "$_blkid_err")
rm -f "$_blkid_err"
case "$_type_rc" in
  0)
    if [ -z "$_type" ]; then
      echo "slipfork: blkid reported success but no filesystem type for $volume_device; wipefs -n says:" >&2
      wipefs -n "$volume_device" >&2
      exit 1
    fi
    if [ "$_type" != "btrfs" ]; then
      echo "slipfork: $volume_device carries filesystem type '$_type', not btrfs; refusing to format (a detected foreign filesystem needs an operator wipe)" >&2
      exit 1
    fi
    ;;
  2)
    if [ -n "$_type" ]; then
      echo "slipfork: blkid exited 2 but reported type '$_type' for $volume_device; refusing to format" >&2
      exit 1
    fi
    if [ "$_format_allowed" -ne 1 ]; then
      echo "slipfork: blank volume detected; re-run with --format-blank after confirming it holds no data" >&2
      exit 1
    fi
    if _wipefs=$(wipefs -n "$volume_device"); then
      _wipefs_rc=0
    else
      _wipefs_rc=$?
    fi
    if [ "$_wipefs_rc" -ne 0 ]; then
      echo "slipfork: wipefs -n $volume_device failed (rc $_wipefs_rc); refusing to format" >&2
      exit 1
    fi
    if [ -n "$(printf '%s' "$_wipefs" | tr -d '[:space:]')" ]; then
      echo "slipfork: wipefs -n reports signatures on $volume_device; refusing to format" >&2
      exit 1
    fi
    # A filesystem can keep label copies at 0..4 MiB; this session proved a 1 MiB probe misses one, so
    # the emptiness proof reads the first 8 MiB and requires every byte to be zero.
    _dd_err=$(mktemp)
    if dd if="$volume_device" of=/dev/null bs=1M count=8 2>"$_dd_err"; then
      _dd_rc=0
    else
      _dd_rc=$?
    fi
    _dd_err_text=$(cat "$_dd_err")
    rm -f "$_dd_err"
    if [ "$_dd_rc" -ne 0 ]; then
      echo "slipfork: reading the first 8 MiB of $volume_device failed (rc $_dd_rc): ${{_dd_err_text:-no stderr}}; refusing to format" >&2
      exit 1
    fi
    if ! cmp -s <(head -c 8388608 "$volume_device") <(head -c 8388608 /dev/zero); then
      echo "slipfork: $volume_device has non-zero data in its first 8 MiB; refusing to format" >&2
      exit 1
    fi
    echo "slipfork: blank volume evidence for $volume_device: blkid TYPE=<none> (rc 2); wipefs -n=<no signatures>; first 8 MiB=all zero"
    mkfs.btrfs -f -L slipfork "$volume_device"
    ;;
  *)
    echo "slipfork: blkid failed for $volume_device (rc $_type_rc): ${{_type_err:-no stderr}}" >&2
    exit 1
    ;;
esac
if _uuid=$(blkid -p -s UUID -o value "$volume_device"); then
  _uuid_rc=0
else
  _uuid_rc=$?
fi
if [ "$_uuid_rc" -ne 0 ] || [ -z "$_uuid" ]; then
  echo "slipfork: could not read the filesystem UUID of $volume_device (rc $_uuid_rc)" >&2
  exit 1
fi
"""
