#!/usr/bin/env python3
"""Writes the CMYK JPEG fixtures in corpus/images (needs Pillow).

Both are 64x64 with four solid quadrants: cyan, magenta (top), yellow,
black (bottom), so a renderer that reads them right shows those colours.

- cmyk-adobe.jpg: as Pillow and Adobe applications write CMYK: an Adobe
  APP14 marker, samples stored inverted (255 for no ink).
- cmyk-plain.jpg: no APP14 marker, samples stored as they are (255 for
  full ink): the inverted image saved by Pillow, its marker then removed.
"""
from pathlib import Path

from PIL import Image, ImageChops

OUT = Path(__file__).resolve().parent.parent / "corpus" / "images"
QUADRANTS = [
    ((0, 0), (255, 0, 0, 0)),     # cyan
    ((32, 0), (0, 255, 0, 0)),    # magenta
    ((0, 32), (0, 0, 255, 0)),    # yellow
    ((32, 32), (0, 0, 0, 255)),   # black
]


def picture():
    image = Image.new("CMYK", (64, 64))
    for (x, y), ink in QUADRANTS:
        image.paste(ink, (x, y, x + 32, y + 32))
    return image


def without_app14(data):
    """Drops APP14 segments from a JPEG, up to its first scan."""
    out = bytearray(data[:2])
    i = 2
    while i < len(data):
        marker = data[i + 1]
        if marker == 0xDA:  # start of scan: the rest is entropy-coded
            out += data[i:]
            break
        length = int.from_bytes(data[i + 2:i + 4], "big")
        if marker != 0xEE:
            out += data[i:i + 2 + length]
        i += 2 + length
    return bytes(out)


def main():
    OUT.mkdir(parents=True, exist_ok=True)
    picture().save(OUT / "cmyk-adobe.jpg", quality=95)
    inverted = OUT / "cmyk-plain.jpg"
    ImageChops.invert(picture()).save(inverted, quality=95)
    inverted.write_bytes(without_app14(inverted.read_bytes()))


if __name__ == "__main__":
    main()
