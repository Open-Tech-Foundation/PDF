#!/usr/bin/env bash
# Have veraPDF check the PDFs the tests wrote as conforming. Each directory
# of target/tmp/verapdf is a flavour (ua1, 1b, 2b, 3a ...): its pass-*.pdf must
# pass it, and its fail-*.pdf must not, so that a check that passes
# everything is noticed.
#
# Uses `verapdf` if it is installed, and otherwise its container image with
# podman or docker. Run through `tsr verapdf`, which writes the files first.
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
dir="$root/target/tmp/verapdf"
image="docker.io/verapdf/cli:${VERAPDF_VERSION:-v1.30.4}"
flavours="${*:-ua1 1b 1a 2b 2u 2a 3b 3u 3a}"

engine=""
if ! type -P verapdf >/dev/null; then
    for candidate in podman docker; do
        if type -P "$candidate" >/dev/null && "$candidate" info >/dev/null 2>&1; then
            engine="$candidate"
            break
        fi
    done
    if [ -z "$engine" ]; then
        echo "veraPDF is not installed, and neither podman nor docker runs" >&2
        exit 1
    fi
    "$engine" image inspect "$image" >/dev/null 2>&1 || "$engine" pull -q "$image" >/dev/null
fi

# Checks one flavour's files. The report has one line a file, `PASS name
# flavour`, then for a failure its rules. veraPDF's exit status is not 0 when
# a file fails, so the lines decide: a file without one has not passed.
check() {
    local flavour="$1" file report status=0
    shopt -s nullglob
    local pass=("$dir/$flavour"/pass-*.pdf) fail=("$dir/$flavour"/fail-*.pdf)
    if [ ${#pass[@]} -eq 0 ] || [ ${#fail[@]} -eq 0 ]; then
        echo "$flavour: no samples; run the otf-pdf-write tests first"
        return 1
    fi
    local run=(verapdf)
    if [ -n "$engine" ]; then
        run=("$engine" run --rm -v "$dir/$flavour:/data:ro" -w /data "$image")
    fi
    report="$(cd "$dir/$flavour" &&
        "${run[@]}" --flavour "$flavour" --format text -v "${pass[@]##*/}" "${fail[@]##*/}" 2>&1)" || true
    echo "$report"
    for file in "${pass[@]##*/}"; do
        grep -qE "^PASS .*$file" <<<"$report" || { echo "$flavour: $file does not conform"; status=1; }
    done
    for file in "${fail[@]##*/}"; do
        grep -qE "^FAIL .*$file" <<<"$report" || { echo "$flavour: $file was not refused"; status=1; }
    done
    return $status
}

pids=()
for flavour in $flavours; do
    check "$flavour" &
    pids+=($!)
done
status=0
for pid in "${pids[@]}"; do
    wait "$pid" || status=1
done
exit $status
