#!/usr/bin/env python3
"""Render the README banner from the example PDFs.

Five pages, all produced by the examples in this repository:

* the invoice            (`invoice`, page 1)
* the certificate        (`showcase`, page 1)
* the event ticket       (`showcase`, page 2)
* the vector chart       (`vector_print`, page 1)
* the print sheet        (`vector_print`, page 3, with bleed and crop marks)

Each page is rendered with poppler, rounded, shadowed and tilted onto a warm
sand field, then downscaled to 1600 x 600. The source PDFs and the banner are
committed under `docs/assets` because GitHub and crates.io serve them from the
repository; `tsr readme:banner` regenerates both, and `tsr readme:assets`
checks them.

Needs `cargo`, `pdftoppm` (poppler-utils) and Pillow (`pip install pillow`).
"""

from __future__ import annotations

import math
import subprocess
import sys
import tempfile
from dataclasses import dataclass
from pathlib import Path

from PIL import Image, ImageDraw, ImageFilter

ROOT = Path(__file__).resolve().parents[1]
OUTPUT = ROOT / "docs" / "assets" / "readme-banner.png"
PDF_DIR = ROOT / "docs" / "assets" / "pdfs"

WIDTH, HEIGHT = 1600, 600
SCALE = 2
CANVAS = (WIDTH * SCALE, HEIGHT * SCALE)
DPI = 200

SAND_STOPS = [
    (0.0, (253, 233, 215)),
    (0.45, (247, 202, 171)),
    (1.0, (232, 163, 127)),
]
CORAL = (224, 122, 31)
TEAL = (13, 92, 99)
PLUM = (120, 62, 80)

PAPER = (253, 246, 227)
INK = (30, 27, 75)


@dataclass(frozen=True)
class Card:
    """One rendered page and where it sits on the 2x canvas."""

    example: str
    page: int
    height: int
    center: tuple[int, int]
    angle: float
    radius: int = 14


# Back to front. Angles are CounterClockwise degrees; the small, uneven
# rotations are what make it look like pages on a desk rather than a grid.
CARDS = [
    Card("vector_print", 0, 570, (2640, 550), 7.0),   # chart
    Card("vector_print", 2, 620, (2160, 480), -5.0),  # print sheet
    Card("showcase", 0, 570, (770, 430), -6.0),       # certificate
    Card("showcase", 1, 295, (1560, 985), 4.0),       # ticket
    Card("invoice", 0, 660, (1390, 510), -1.0),       # invoice, front
]


def run_example(example: str) -> Path:
    """Build one example and return its PDF.

    The PDFs are written beside the banner rather than under `target/`: they
    are small, and keeping them in the repository lets readers download and
    open the pages instead of only seeing the collage.
    """
    PDF_DIR.mkdir(parents=True, exist_ok=True)
    pdf = PDF_DIR / f"{example}.pdf"
    subprocess.run(
        [
            "cargo",
            "run",
            "--quiet",
            "-p",
            "otf-pdf-write",
            "--example",
            example,
            "--",
            str(pdf),
        ],
        cwd=ROOT,
        check=True,
    )
    return pdf


def render(pdf: Path, page: int) -> Image.Image:
    """Render one 0-based page, at DPI, to an RGB image."""
    with tempfile.TemporaryDirectory() as directory:
        prefix = Path(directory) / "page"
        subprocess.run(
            [
                "pdftoppm",
                "-png",
                "-r",
                str(DPI),
                "-f",
                str(page + 1),
                "-l",
                str(page + 1),
                "-singlefile",
                str(pdf),
                str(prefix),
            ],
            check=True,
        )
        return Image.open(prefix.with_suffix(".png")).convert("RGB")


def rounded_mask(size: tuple[int, int], radius: int) -> Image.Image:
    """An anti-aliased rounded rectangle mask at `size`."""
    supersample = 4
    width, height = size
    mask = Image.new("L", (width * supersample, height * supersample), 0)
    draw = ImageDraw.Draw(mask)
    draw.rounded_rectangle(
        (0, 0, width * supersample - 1, height * supersample - 1),
        radius=radius * supersample,
        fill=255,
    )
    return mask.resize(size, Image.LANCZOS)


def background() -> Image.Image:
    """A warm sand field with coral, teal and plum glows, so the cards do not
    float on flat colour and the palette is not another shade of navy."""
    top = Image.new("RGB", (1, CANVAS[1]))
    pixels = top.load()
    for y in range(CANVAS[1]):
        t = y / (CANVAS[1] - 1)
        for (start, low), (end, high) in zip(SAND_STOPS, SAND_STOPS[1:]):
            if t <= end:
                blend = (t - start) / (end - start)
                pixels[0, y] = tuple(
                    round(a + (b - a) * blend) for a, b in zip(low, high)
                )
                break
        else:
            pixels[0, y] = SAND_STOPS[-1][1]
    image = top.resize(CANVAS, Image.BICUBIC).convert("RGBA")

    def glow(center: tuple[int, int], radius: int, colour: tuple[int, int, int], peak: int) -> None:
        size = radius * 2
        mask = Image.new("L", (size, size), 0)
        pixels = mask.load()
        for y in range(size):
            dy = (y - radius) / radius
            for x in range(size):
                dx = (x - radius) / radius
                distance = math.hypot(dx, dy)
                if distance < 1.0:
                    value = (1.0 - distance) ** 2.4
                    pixels[x, y] = round(value * peak)
        layer = Image.new("RGBA", (size, size), (*colour, 0))
        layer.putalpha(mask)
        image.alpha_composite(layer, (center[0] - radius, center[1] - radius))

    glow((1180, 420), 950, CORAL, 60)
    glow((2400, 500), 800, TEAL, 46)
    glow((1750, 1050), 680, PLUM, 34)
    return image


def place(canvas: Image.Image, card: Card, image: Image.Image) -> None:
    """Round, shadow, tilt and paste one page onto the canvas."""
    width = round(image.width * card.height / image.height)
    image = image.resize((width, card.height), Image.LANCZOS)

    mask = rounded_mask(image.size, card.radius)
    page = image.convert("RGBA")
    page.putalpha(mask)

    shadow = Image.new("RGBA", image.size, (0, 0, 0, 0))
    shadow.putalpha(mask.point(lambda value: value * 90 // 255))
    shadow = shadow.filter(ImageFilter.GaussianBlur(18))

    page = page.rotate(card.angle, resample=Image.BICUBIC, expand=True)
    shadow = shadow.rotate(card.angle, resample=Image.BICUBIC, expand=True)

    def corner(layer: Image.Image, offset: tuple[int, int]) -> tuple[int, int]:
        return (
            card.center[0] - layer.width // 2 + offset[0],
            card.center[1] - layer.height // 2 + offset[1],
        )

    canvas.alpha_composite(shadow, corner(shadow, (8, 22)))
    canvas.alpha_composite(page, corner(page, (0, 0)))


def main() -> int:
    missing = [
        tool
        for tool in ("cargo", "pdftoppm")
        if subprocess.run(
            ["which", tool], capture_output=True, check=False
        ).returncode
    ]
    if missing:
        print(f"missing: {', '.join(missing)}", file=sys.stderr)
        return 1

    pdfs = {example: run_example(example) for example in sorted({c.example for c in CARDS})}
    canvas = background()
    for card in CARDS:
        place(canvas, card, render(pdfs[card.example], card.page))

    banner = canvas.convert("RGB").resize((WIDTH, HEIGHT), Image.LANCZOS)
    OUTPUT.parent.mkdir(parents=True, exist_ok=True)
    banner.save(OUTPUT, optimize=True)
    print(f"wrote {OUTPUT.relative_to(ROOT)} ({banner.width}x{banner.height}, {OUTPUT.stat().st_size} bytes)")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
