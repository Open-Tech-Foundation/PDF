#!/usr/bin/env bash
# Run every fuzz target briefly: a regression gate, not a discovery campaign.
# `-max_total_time` bounds each run; any crash fails it, and so does a target
# if under 20% of its inputs got as far as what it tests, or if it does not
# report that. Each says at its top what counts. The hand-made files in
# corpus/malformed and corpus/encrypted, and those in corpus/text, seed the
# ones that read. Needs cargo-fuzz and a nightly toolchain.
#
#   scripts/fuzz.sh [seconds-per-target [target...]]   (default 30, all)
#
# With targets named, several of these can run side by side. FUZZ_CORPUS is
# where inputs found are kept, by default fuzz/corpus: a run starts by reading
# them all, which takes longer than a short run if they are many.
#
# `--target` is the nightly toolchain's host, passed explicitly: cargo-fuzz
# otherwise defaults to the triple it was itself built for, and a prebuilt
# cargo-fuzz (as CI installs) is static musl, for which no std is installed.
set -euo pipefail

seconds="${1:-30}"
shift || true
targets=("$@")
if [ ${#targets[@]} -eq 0 ]; then
    targets=(header lexer filters document save content text write)
fi
target="$(rustc +nightly -vV | sed -n 's/^host: //p')"
root="$(cd "$(dirname "$0")/.." && pwd)"
cd "$root/fuzz"
corpus="${FUZZ_CORPUS:-corpus}"
log="$(mktemp)"
trap 'rm -f "$log"' EXIT

# A scene takes a few hundred bytes to say anything, more than libFuzzer finds
# by itself in a short run, so `write` starts from long inputs. The generator
# is seeded: they are always the same.
write_seeds() {
    mkdir -p "$1"
    python3 - "$1" <<'PY'
import pathlib, random, sys
source = random.Random(1)
for i in range(600):
    data = source.randbytes(source.randrange(200, 1500))
    pathlib.Path(sys.argv[1], f"{i:03}").write_bytes(data)
PY
}

for fuzz_target in "${targets[@]}"; do
    mkdir -p "$corpus/$fuzz_target"
    # libFuzzer writes to the first directory only; the rest are read.
    seeds=("$corpus/$fuzz_target")
    if [ "$fuzz_target" = write ]; then
        write_seeds "$corpus/write-seeds"
        seeds+=("$corpus/write-seeds")
    else
        seeds+=("$root/corpus/malformed" "$root/corpus/encrypted" "$root/corpus/text")
    fi
    cargo +nightly fuzz run --target "$target" "$fuzz_target" "${seeds[@]}" \
        -- -max_total_time="$seconds" 2>&1 | tee "$log"
    reach="$(sed -n 's/^reach: //p' "$log" | tail -n 1)"
    if [ -z "$reach" ]; then
        echo "FAIL $fuzz_target: it did not report its reach"
        exit 1
    fi
    percent="${reach##*, }"
    if [ "${percent%\%}" -lt 20 ]; then
        echo "FAIL $fuzz_target: only $reach reached what it tests; 20% must"
        exit 1
    fi
    echo "ok $fuzz_target: $reach reached what it tests"
done
