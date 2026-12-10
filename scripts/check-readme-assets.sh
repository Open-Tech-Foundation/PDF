#!/usr/bin/env bash
# The README banner is generated from the examples, but its bytes are
# committed: GitHub and crates.io both serve it from the repository, so a
# missing, resized or oversized image would ship. Check that it exists, has
# the dimensions the composition script produces, stays within its size
# budget, and is still referenced by the README.
set -euo pipefail

cd "$(dirname "$0")/.."

asset=docs/assets/readme-banner.png
width=1600
height=600
limit=1200000

if [ ! -f "$asset" ]; then
    echo "✗ $asset is missing; run ./scripts/generate-readme-banner.py" >&2
    exit 1
fi

python3 - "$asset" "$width" "$height" "$limit" <<'PY'
import struct
import sys

path, width, height, limit = sys.argv[1], int(sys.argv[2]), int(sys.argv[3]), int(sys.argv[4])
with open(path, "rb") as file:
    data = file.read()
if data[:8] != b"\x89PNG\r\n\x1a\n":
    raise SystemExit(f"✗ {path} is not a PNG")
if data[12:16] != b"IHDR":
    raise SystemExit(f"✗ {path} does not start with IHDR")
actual_width, actual_height = struct.unpack(">II", data[16:24])
if (actual_width, actual_height) != (width, height):
    raise SystemExit(
        f"✗ {path} is {actual_width}x{actual_height}, expected {width}x{height}"
    )
if len(data) > limit:
    raise SystemExit(
        f"✗ {path} is {len(data)} bytes, over the {limit} byte budget"
    )
print(f"✓ {path}: {actual_width}x{actual_height}, {len(data)} bytes")
PY

if ! grep -q "docs/assets/readme-banner.png" README.md; then
    echo "✗ README.md does not reference $asset" >&2
    exit 1
fi

# The pages behind the banner are committed too, so a reader can download the
# PDFs rather than only see the collage. They must be real, complete files.
pdfs=(docs/assets/pdfs/invoice.pdf docs/assets/pdfs/showcase.pdf docs/assets/pdfs/vector_print.pdf)
for pdf in "${pdfs[@]}"; do
    if [ ! -f "$pdf" ]; then
        echo "✗ $pdf is missing; run ./scripts/generate-readme-banner.py" >&2
        exit 1
    fi
done

python3 - "${pdfs[@]}" <<'PY'
import sys

limit = 300_000
for path in sys.argv[1:]:
    with open(path, "rb") as file:
        data = file.read()
    if not data.startswith(b"%PDF-") or b"%%EOF" not in data[-1024:]:
        raise SystemExit(f"✗ {path} is not a complete PDF")
    if len(data) > limit:
        raise SystemExit(f"✗ {path} is {len(data)} bytes, over the {limit} byte budget")
    print(f"✓ {path}: {len(data)} bytes")
PY
