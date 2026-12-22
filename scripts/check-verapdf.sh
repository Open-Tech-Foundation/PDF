#!/usr/bin/env bash
# Have veraPDF check the PDFs the tests wrote as conforming: every
# target/tmp/ua/pass-*.pdf must pass PDF/UA-1, and every fail-*.pdf must not,
# so that a check that passes everything is noticed.
#
# Uses `verapdf` if it is installed, and otherwise its container image with
# podman or docker. Run through `tsr verapdf`, which writes the files first.
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
dir="$root/target/tmp/ua"
image="docker.io/verapdf/cli:${VERAPDF_VERSION:-v1.30.4}"

shopt -s nullglob
pass=("$dir"/pass-*.pdf)
fail=("$dir"/fail-*.pdf)
if [ ${#pass[@]} -eq 0 ] || [ ${#fail[@]} -eq 0 ]; then
    echo "no samples in $dir; run the otf-pdf-write tests first" >&2
    exit 1
fi

verapdf() {
    if type -P verapdf >/dev/null; then
        (cd "$dir" && command verapdf "$@")
        return
    fi
    for engine in podman docker; do
        if type -P "$engine" >/dev/null && "$engine" info >/dev/null 2>&1; then
            "$engine" run --rm -v "$dir:/data:ro" -w /data "$image" "$@"
            return
        fi
    done
    echo "veraPDF is not installed, and neither podman nor docker runs" >&2
    return 127
}

# One line a file, `PASS name profile`, then for a failure its rules. The
# exit status is not 0 when a file fails, so the lines decide.
report="$(verapdf --flavour ua1 --format text -v "${pass[@]##*/}" "${fail[@]##*/}")" || [ $? -ne 127 ]
echo "$report"

status=0
for file in "${pass[@]##*/}"; do
    grep -qE "^PASS .*$file" <<<"$report" || { echo "$file does not conform" >&2; status=1; }
done
for file in "${fail[@]##*/}"; do
    grep -qE "^FAIL .*$file" <<<"$report" || { echo "$file was not refused" >&2; status=1; }
done
exit $status
