#!/usr/bin/env bash
# Run every fuzz target briefly: a regression gate, not a discovery campaign.
# `-max_total_time` bounds each run; any crash fails it. The hand-made files in
# corpus/malformed and corpus/encrypted seed
# every target. Needs cargo-fuzz and a nightly toolchain.
#
#   scripts/fuzz.sh [seconds-per-target]   (default 30)
#
# `--target` is the nightly toolchain's host, passed explicitly: cargo-fuzz
# otherwise defaults to the triple it was itself built for, and a prebuilt
# cargo-fuzz (as CI installs) is static musl, for which no std is installed.
set -euo pipefail

seconds="${1:-30}"
target="$(rustc +nightly -vV | sed -n 's/^host: //p')"
root="$(cd "$(dirname "$0")/.." && pwd)"
cd "$root/fuzz"

# A scene takes a few hundred bytes to say anything, more than libFuzzer finds
# by itself in a short run, so `write` starts from long inputs too. The
# generator is seeded: they are always the same.
seeds="$root/fuzz/corpus/write-seeds"
mkdir -p "$seeds"
python3 - "$seeds" <<'PY'
import pathlib, random, sys
source = random.Random(1)
for i in range(600):
    data = source.randbytes(source.randrange(200, 1500))
    pathlib.Path(sys.argv[1], f"{i:03}").write_bytes(data)
PY

for fuzz_target in header lexer filters document save content text write; do
    mkdir -p "corpus/$fuzz_target"
    extra=()
    [ "$fuzz_target" = write ] && extra=("$seeds")
    cargo +nightly fuzz run --target "$target" "$fuzz_target" \
        "corpus/$fuzz_target" "$root/corpus/malformed" "$root/corpus/encrypted" "$root/corpus/text" "${extra[@]}" \
        -- -max_total_time="$seconds"
done
