# The marker never appears while cloud-init still runs: `up` prints the logs and deletes nothing.
echo "cloud-init boom" >&2
exit 1
