#!/usr/bin/env python3
"""Measure how readers take letter-spaced text (docs/DECISIONS.md, D66).

Writes the word INVOICE in Helvetica at 13 sizes for each spacing, three ways:

  TJ   a gap after each glyph
  Tc   character spacing, no gaps
  AT   character spacing inside /Span << /ActualText (INVOICE) >>

and counts the sizes at which each reader gives the word back whole. Then it
writes a Hebrew word letter by letter and inside /ActualText, and a tagged
paragraph with and without a span nested in its content.

Needs poppler (pdftotext, pdfinfo), and for pdf.js Node and
`npm ci --prefix scripts/pdfjs`; without those its columns are left out. The
results are poppler's and pdf.js's, so they may change with their versions.

    python3 scripts/measure-letter-spacing.py
"""

import json
import pathlib
import shutil
import subprocess
import tempfile

ROOT = pathlib.Path(__file__).resolve().parent.parent
SIZES = [7, 8, 9, 10, 11, 12, 13.5, 14, 16, 18, 20, 24, 30]
SPACINGS = [0.025, 0.05, 0.1, 0.15, 0.2, 0.3, 0.4]
WORD = "INVOICE"
WAYS = ["TJ", "Tc", "AT"]

PDFJS = """
import { readFileSync } from "node:fs";
const [module, ...files] = process.argv.slice(2);
const pdfjs = await import(module);
const out = {};
for (const file of files) {
  const data = new Uint8Array(readFileSync(file));
  const doc = await pdfjs.getDocument({ data, verbosity: 0 }).promise;
  const { items } = await (await doc.getPage(1)).getTextContent();
  out[file] = items.map((i) => i.str + (i.hasEOL ? "\\n" : "")).join("");
}
console.log(JSON.stringify(out));
"""


def pdf(path, content, extra=(), catalog="", page="", font=""):
    """A one-page file; `extra` are objects 6 and on."""
    stream = lambda s: f"<< /Length {len(s)} >> stream\n{s}\nendstream"
    objects = [
        f"<< /Type /Catalog /Pages 2 0 R {catalog} >>",
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 600 800] /Contents 4 0 R "
        f"/Resources << /Font << /F 5 0 R >> >> {page} >>",
        stream(content),
        f"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica {font} >>",
        *extra,
    ]
    out, offsets = "%PDF-1.7\n", []
    for i, body in enumerate(objects):
        offsets.append(len(out))
        out += f"{i + 1} 0 obj\n{body}\nendobj\n"
    count, start = len(objects) + 1, len(out)
    out += f"xref\n0 {count}\n0000000000 65535 f \n"
    out += "".join(f"{at:010} 00000 n \n" for at in offsets)
    out += f"trailer << /Size {count} /Root 1 0 R >>\nstartxref\n{start}\n%%EOF\n"
    path.write_text(out, encoding="latin-1")


def shown(way, spacing, size):
    if way == "TJ":
        gap = f" {-spacing * 1000:.6f} "
        return "[" + gap.join(f"({c})" for c in WORD) + "] TJ"
    text = f"{spacing * size:.6f} Tc ({WORD}) Tj"
    if way == "AT":
        text = f"/Span << /ActualText ({WORD}) >> BDC {text} EMC"
    return text


def run(*command):
    return subprocess.run(command, capture_output=True, text=True, check=True).stdout


def whole(text):
    return sum(line.strip("\f ") == WORD for line in text.splitlines())


def words(folder):
    files = {}
    for spacing in SPACINGS:
        for way in WAYS:
            path = files[spacing, way] = folder / f"{way}-{spacing}.pdf"
            lines = (
                f"BT /F {size} Tf 1 0 0 1 20 {780 - 22 * i} Tm {shown(way, spacing, size)} ET"
                for i, size in enumerate(SIZES)
            )
            pdf(path, "\n".join(lines))
    readers = {
        "pdftotext": lambda f: run("pdftotext", f, "-"),
        "pdftotext -raw": lambda f: run("pdftotext", "-raw", f, "-"),
    }
    module = ROOT / "scripts/pdfjs/node_modules/pdfjs-dist/legacy/build/pdf.mjs"
    if shutil.which("node") and module.exists():
        script = folder / "read.mjs"
        script.write_text(PDFJS)
        texts = json.loads(run("node", script, module, *files.values()))
        readers["pdf.js"] = lambda f: texts[str(f)]
    else:
        print("no pdf.js: run npm ci --prefix scripts/pdfjs\n")

    print(f"{WORD} read back whole, of {len(SIZES)} sizes\n")
    print("| Spacing | Reader | " + " | ".join(WAYS) + " |")
    print("|---|---|" + "---|" * len(WAYS))
    for spacing in SPACINGS:
        for name, read in readers.items():
            counts = " | ".join(str(whole(read(files[spacing, way]))) for way in WAYS)
            print(f"| {spacing} em | {name} | {counts} |")


def right_to_left(folder):
    word = "\u05e9\u05dc\u05d5\u05dd"
    # Drawn from left to right, so the last letter first.
    pairs = " ".join(f"<{0x41 + i:02x}> <{ord(c):04x}>" for i, c in enumerate(reversed(word)))
    cmap = (
        "1 begincodespacerange <00> <ff> endcodespacerange "
        f"4 beginbfchar {pairs} endbfchar"
    )
    cmap = f"<< /Length {len(cmap)} >> stream\n{cmap}\nendstream"
    letters = "[(A) -100 (B) -100 (C) -100 (D)] TJ"
    span = f"/Span << /ActualText <feff{word.encode('utf-16-be').hex()}> >> BDC {letters} EMC"
    print("\nA letter-spaced Hebrew word, in pdftotext\n")
    for name, body in [("letter by letter", letters), ("in /ActualText", span)]:
        path = folder / "rtl.pdf"
        pdf(path, f"BT /F 20 Tf 20 100 Td {body} ET", [cmap], font="/ToUnicode 6 0 R")
        found = "".join(c for c in run("pdftotext", path, "-") if c.isalpha())
        verdict = {word: "right", word[::-1]: "backwards"}.get(found, repr(found))
        print(f"- {name}: {verdict}")


def nested(folder):
    span = "/Span << {} >> BDC (TWO) Tj EMC"
    print("\nONE TWO THREE in a tagged paragraph, in pdfinfo -struct-text\n")
    for name, middle in [
        ("no span", "(TWO) Tj"),
        ("/ActualText span nested", span.format("/ActualText (TWO)")),
        ("/Lang span nested", span.format("/Lang (en)")),
    ]:
        path = folder / "nested.pdf"
        body = f"/P << /MCID 0 >> BDC (ONE ) Tj {middle} ( THREE) Tj EMC"
        pdf(
            path,
            f"BT /F 12 Tf 20 100 Td {body} ET",
            [
                "<< /Type /StructTreeRoot /K 7 0 R /ParentTree << /Nums [0 [7 0 R]] >> >>",
                "<< /Type /StructElem /S /P /P 6 0 R /Pg 3 0 R /K 0 >>",
            ],
            catalog="/MarkInfo << /Marked true >> /StructTreeRoot 6 0 R",
            page="/StructParents 0",
        )
        text = run("pdfinfo", "-struct-text", path).split('"')[1]
        print(f"- {name}: {text}")


def main():
    version = subprocess.run(["pdftotext", "-v"], capture_output=True, text=True)
    print(version.stderr.splitlines()[0])
    package = ROOT / "scripts/pdfjs/node_modules/pdfjs-dist/package.json"
    if package.exists():
        print("pdf.js", json.loads(package.read_text())["version"])
    print()
    with tempfile.TemporaryDirectory() as folder:
        folder = pathlib.Path(folder)
        words(folder)
        right_to_left(folder)
        nested(folder)


if __name__ == "__main__":
    main()
