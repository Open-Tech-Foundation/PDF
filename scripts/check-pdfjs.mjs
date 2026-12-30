#!/usr/bin/env node
// Reads the PDFs the creation acceptance test wrote (PLAN Phase 6) with
// pdf.js: each must load and render without a pdf.js warning, draw ink,
// and, unless marked render-only, give back its text. Text is compared
// word for word; for right-to-left samples, letters and digits in order,
// as for poppler (D38). Each `NAME.pdf` has a `NAME.txt`: on its first
// line its direction (`ltr`/`rtl`) and `text` or `render-only`, then the
// text; or `ltr pixels`, then lines `x y r g b` of what the first page shows
// at 72 dpi, each within 12 of 255. pdf.js's text layer reads neither `/ActualText` spans nor
// right-to-left order, so complex scripts are render-only: they come out
// garbled from Chromium and LibreOffice files too (D45).
//
//   npm ci --prefix scripts/pdfjs
//   node scripts/check-pdfjs.mjs [DIR]     (default target/tmp/acceptance)
//
// pdf.js is pinned in scripts/pdfjs/package.json: a dev tool, never a
// dependency of the crates.

import { readdirSync, readFileSync } from "node:fs";
import { createRequire } from "node:module";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const require = createRequire(join(here, "pdfjs", "package.json"));
const pdfjsRoot = dirname(require.resolve("pdfjs-dist/package.json"));
const pdfjs = await import(join(pdfjsRoot, "legacy", "build", "pdf.mjs"));

const dir = resolve(process.argv[2] ?? join(here, "..", "target", "tmp", "acceptance"));
const files = readdirSync(dir).filter((f) => f.endsWith(".pdf")).sort();
if (files.length === 0) {
  console.error(`no PDFs in ${dir}: run cargo test -p otf-pdf-write --test acceptance first`);
  process.exit(1);
}

// pdf.js reports problems through console.log ("Warning: ...").
const warnings = [];
const log = console.log;
console.log = (...args) => {
  const line = args.join(" ");
  if (/^Warning:/.test(line)) warnings.push(line);
  else log(...args);
};

const words = (s) => s.split(/\s+/).filter(Boolean).join(" ");
const letters = (s) => [...s].filter((c) => /[\p{L}\p{N}]/u.test(c)).join("");

let failed = 0;
for (const file of files) {
  const name = file.replace(/\.pdf$/, "");
  const [first, ...rest] = readFileSync(join(dir, `${name}.txt`), "utf8").split("\n");
  const [direction, mode = "text"] = first.split(" ");
  const expected = rest.join("\n");
  warnings.length = 0;
  const problems = [];
  try {
    const doc = await pdfjs.getDocument({
      data: new Uint8Array(readFileSync(join(dir, file))),
      verbosity: pdfjs.VerbosityLevel.WARNINGS,
      cMapUrl: join(pdfjsRoot, "cmaps") + "/",
      cMapPacked: true,
      standardFontDataUrl: join(pdfjsRoot, "standard_fonts") + "/",
      disableFontFace: true,
    }).promise;
    let text = "";
    let ink = 0;
    let shown;
    for (let n = 1; n <= doc.numPages; n++) {
      const page = await doc.getPage(n);
      const content = await page.getTextContent();
      text += content.items.map((i) => i.str + (i.hasEOL ? "\n" : "")).join("") + "\n";
      const viewport = page.getViewport({ scale: 1 });
      const { canvas, context } = doc.canvasFactory.create(
        Math.ceil(viewport.width),
        Math.ceil(viewport.height),
      );
      await page.render({ canvas, canvasContext: context, viewport }).promise;
      const pixels = context.getImageData(0, 0, canvas.width, canvas.height).data;
      shown ??= { pixels, width: canvas.width };
      for (let i = 0; i < pixels.length; i += 4) {
        // Dark, opaque pixels: text and rules, not the paper.
        if (pixels[i + 3] > 200 && pixels[i] + pixels[i + 1] + pixels[i + 2] < 300) ink++;
      }
    }
    const same =
      direction === "rtl"
        ? letters(text) === letters(expected)
        : words(text) === words(expected);
    if (!same && mode === "text") problems.push(`text differs:\n    got:      ${words(text)}\n    expected: ${words(expected)}`);
    if (mode === "pixels") {
      for (const line of expected.split("\n").filter(Boolean)) {
        const [x, y, ...color] = line.split(" ").map(Number);
        const at = (y * shown.width + x) * 4;
        const got = [...shown.pixels.slice(at, at + 3)];
        if (got.some((v, i) => Math.abs(v - color[i]) > 12)) {
          problems.push(`at ${x}, ${y}: ${got}, not ${color}`);
        }
      }
    }
    if (ink < 500) problems.push(`almost nothing drawn (${ink} dark pixels)`);
    await doc.loadingTask.destroy();
  } catch (e) {
    problems.push(`cannot read: ${e}`);
  }
  problems.push(...warnings.map((w) => `pdf.js: ${w}`));
  if (problems.length > 0) {
    failed++;
    log(`FAIL ${name}`);
    for (const p of problems) log(`  ${p}`);
  } else {
    log(`ok   ${name}${mode === "text" ? "" : " (rendered; text not compared)"}`);
  }
}
log(`${files.length - failed} of ${files.length} read by pdf.js ${pdfjs.version}`);
process.exit(failed > 0 ? 1 : 0);
