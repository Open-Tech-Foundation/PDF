# Test images

Written by `scripts/generate-test-images.py` (Pillow) for the creation tests
in `crates/otf-pdf-write/tests/images.rs`. Each is 64×64 with four solid
quadrants: cyan, magenta (top), yellow, black (bottom).

| File | What |
|---|---|
| `cmyk-adobe.jpg` | CMYK with an Adobe `APP14` marker, samples inverted, as Adobe applications write them |
| `cmyk-unmarked.jpg` | The same file without its marker: samples inverted, and nothing says so |
