# Hourly, over every target dir kache saw a build use: agents' builds leave a unit per lockfile, sibling manifest
# or feature change several times a day, and kache's own unit cleanup never runs here (it refuses a receipt for a
# workspace holding a symlink, as every devshell's .pre-commit-config.yaml).
set -euo pipefail
shopt -s nullglob

failed=0
while read -r t; do
	[[ -d $t ]] || continue
	proj="$(dirname "$t")"
	# cargo-sweep unlinks inside the fingerprint tree cargo reads, so only under the target's build lock; a busy target waits a round
	if [[ $(basename "$t") == target && -f $proj/Cargo.toml && -f $t/debug/.cargo-lock ]]; then
		rc=0
		flock -n -E 75 "$t/debug/.cargo-lock" cargo-sweep sweep --time 2 "$proj" || rc=$?
		case $rc in
		0) ;;
		75) echo "$t: building, next round" ;;
		*)
			echo "$t: cargo-sweep exited $rc" >&2
			failed=1
			;;
		esac
	fi
	# kache sets rustc's incremental dirs aside per crate hash and never collects them; rustc rebuilds a missing one whole
	while read -r p; do
		fd -t d --max-depth 1 --changed-before 6h . "$p" -X rm -rf
		for k in "$p"/*/; do
			# rustc reads only a crate's newest finalized session, and deletes the older ones itself, but not under kache's dir
			mapfile -t s < <(fd -t d --max-depth 1 -E '*-working' '^s-' "$k" | sort) # s-<base36 micros>-…, fixed width
			((${#s[@]} > 1)) || continue
			for x in "${s[@]:0:${#s[@]}-1}"; do
				n="$(basename "$x")"
				rm -rf -- "$x" "$k${n%-*}.lock"
			done
		done
	done < <(fd -HI -t d -g incremental.kache-preserved --max-depth 3 . "$t")
done < <(kache targets --json | jq -r '.targets[].path')
exit "$failed"
