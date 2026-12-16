//! Fonts end to end: CID-keyed CFF (CJK), variable fonts at a position,
//! and CFF2. Each run is rendered by poppler next to the same glyphs drawn
//! as outlines from `otf-fonts`, so a wrong code (a glyph ID where a CID
//! belongs) or a wrong instance shows as different pixels; the text is read
//! back through our extractor and `pdftotext`.
#![allow(clippy::unwrap_used, clippy::indexing_slicing, clippy::panic)]

use std::path::PathBuf;
use std::process::Command;

use otf_fonts::{Font, GlyphId, LayoutOptions, PathCommand, Shaper, Tag, Variations, layout};
use otf_pdf_doc::{Document, SaveOptions};
use otf_pdf_syntax::{Dict, Object, OpenOptions};
use otf_pdf_text::TextExtractor;
use otf_pdf_write::color::Color;
use otf_pdf_write::geom::{Affine, Path, Point, Size, Vec2};
use otf_pdf_write::scene::{
    FillRule, FontIdentity, FontRef, Glyph, GlyphOptions, Paint, PaintColor, Scene, SceneBuilder,
    SceneUnit, SourceText,
};
use otf_pdf_write::{Error, PdfWriter};

const SIZE: f32 = 48.0;
/// The top-left of the text: glyph positions are from the line top.
const ORIGIN: (f64, f64) = (10.0, 10.0);
const PAGE: Size = Size::new(800.0, 100.0);

fn font(name: &str) -> Font {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../corpus/fonts")
        .join(name);
    Font::from_bytes(std::fs::read(path).unwrap().into(), 0).unwrap()
}

/// `settings` as the run coordinates a scene carries: every axis of `font`
/// in `fvar` order, user-space, defaults where not set.
fn coords(font: &Font, settings: &[(&[u8; 4], f32)]) -> Vec<f32> {
    font.info()
        .axes
        .iter()
        .map(|a| {
            settings
                .iter()
                .find(|(t, _)| Tag::new(t) == a.tag)
                .map_or(a.default, |(_, v)| *v)
        })
        .collect()
}

fn location(settings: &[(&[u8; 4], f32)]) -> Variations {
    settings.iter().fold(Variations::new(), |v, (t, value)| {
        v.set(Tag::new(t), *value)
    })
}

/// `text` shaped with `font` at `at`: glyphs, their clusters.
fn shape(font: &Font, at: &Variations, text: &str) -> (Vec<Glyph>, Vec<u32>) {
    let shaper = Shaper::new(font, at).unwrap();
    let laid = layout(&[shaper], text, &LayoutOptions::new(SIZE)).unwrap();
    assert!(laid.missing.is_empty(), "uncovered: {:?}", laid.missing);
    let mut glyphs = Vec::new();
    let mut clusters = Vec::new();
    for run in laid.lines.iter().flat_map(|l| &l.runs) {
        for g in &run.glyphs {
            glyphs.push(Glyph {
                id: g.id.0,
                x: g.x,
                y: g.y,
            });
            clusters.push(g.cluster);
        }
    }
    (glyphs, clusters)
}

fn black() -> Paint {
    let black: PaintColor = Color::from_rgba8_hex(0x000000ff).into();
    Paint::Solid(black)
}

fn at() -> Affine {
    Affine::translate(Vec2::new(ORIGIN.0, ORIGIN.1))
}

/// Records `font` as handle 0, the handle the writer is given it as
/// (2D-Engine D-97).
fn record_font(b: &mut SceneBuilder<'_>, font: &Font) {
    b.add_font(
        FontRef(0),
        FontIdentity::new(font.fingerprint(), font.index()),
    )
    .unwrap();
}

/// A page with `text` drawn as text at `settings`.
fn text_page(w: &mut PdfWriter, font: &Font, settings: &[(&[u8; 4], f32)], text: &str) {
    let (glyphs, clusters) = shape(font, &location(settings), text);
    let coords = coords(font, settings);
    let mut scene = Scene::with_unit(SceneUnit::Point);
    let mut b = SceneBuilder::new(&mut scene);
    record_font(&mut b, font);
    let variations = b.intern_variations(&coords).unwrap();
    b.draw_glyphs(
        FontRef(0),
        SIZE,
        at(),
        &black(),
        &glyphs,
        GlyphOptions {
            variations,
            ..GlyphOptions::default()
        },
        Some(SourceText::with_clusters(text, &clusters)),
    )
    .unwrap();
    b.finish().unwrap();
    w.add_scene(&scene, PAGE).unwrap();
}

/// The same glyphs filled as outlines, from `otf-fonts` at `settings`.
fn outline_page(font: &Font, settings: &[(&[u8; 4], f32)], text: &str) -> Vec<u8> {
    let at_location = location(settings);
    let (glyphs, _) = shape(font, &at_location, text);
    let instance = font.instance(SIZE, &at_location).unwrap();
    let mut b = Path::builder();
    for g in &glyphs {
        let Ok(path) = instance.path(GlyphId(g.id)) else {
            continue;
        };
        // Font space is y up; the scene's is y down.
        let p = |x: f32, y: f32| Point::new(f64::from(g.x + x), f64::from(g.y - y));
        for c in path.commands {
            match c {
                PathCommand::MoveTo(x, y) => {
                    b.move_to(p(x, y));
                }
                PathCommand::LineTo(x, y) => {
                    b.line_to(p(x, y));
                }
                PathCommand::QuadTo(x1, y1, x, y) => {
                    b.quad_to(p(x1, y1), p(x, y));
                }
                PathCommand::CurveTo(x1, y1, x2, y2, x, y) => {
                    b.curve_to(p(x1, y1), p(x2, y2), p(x, y));
                }
                _ => {
                    b.close();
                }
            }
        }
    }
    let path = b.finish();
    let mut scene = Scene::with_unit(SceneUnit::Point);
    let mut sb = SceneBuilder::new(&mut scene);
    sb.fill(FillRule::NonZero, at(), &black(), &path).unwrap();
    sb.finish().unwrap();
    let mut w = PdfWriter::new();
    w.add_scene(&scene, PAGE).unwrap();
    save(w)
}

fn save(w: PdfWriter) -> Vec<u8> {
    w.finish().unwrap().save(&SaveOptions::default()).unwrap()
}

fn open(bytes: &[u8]) -> Document {
    Document::open(bytes.to_vec(), OpenOptions::default()).unwrap()
}

fn extracted(bytes: &[u8]) -> String {
    TextExtractor::new(&open(bytes)).text().unwrap()
}

fn scratch(name: &str, bytes: &[u8]) -> Option<PathBuf> {
    let dir = std::env::temp_dir().join("otf-pdf-write-fonts");
    std::fs::create_dir_all(&dir).ok()?;
    let path = dir.join(name);
    std::fs::write(&path, bytes).ok()?;
    Some(path)
}

/// The renderers a page is checked with: poppler, and Ghostscript, which
/// read fonts differently enough that a page must look right in both.
#[derive(Debug, Clone, Copy)]
enum Renderer {
    Poppler,
    Ghostscript,
}

/// Page `page` (1-based) rendered in grey at 72 dpi, if the renderer is
/// installed.
fn render(bytes: &[u8], page: usize, name: &str) -> Option<Vec<u8>> {
    render_with(Renderer::Poppler, bytes, page, name)
}

fn render_with(renderer: Renderer, bytes: &[u8], page: usize, name: &str) -> Option<Vec<u8>> {
    let path = scratch(name, bytes)?;
    let page = page.to_string();
    let out = match renderer {
        Renderer::Poppler => Command::new("pdftoppm")
            .args(["-r", "72", "-gray", "-singlefile", "-f", &page, "-l", &page])
            .arg(&path)
            .output(),
        Renderer::Ghostscript => Command::new("gs")
            .args([
                "-q",
                "-dNOPAUSE",
                "-dBATCH",
                "-dSAFER",
                "-sDEVICE=pgmraw",
                "-r72",
            ])
            .arg(format!("-dFirstPage={page}"))
            .arg(format!("-dLastPage={page}"))
            .args(["-sOutputFile=-"])
            .arg(&path)
            .output(),
    }
    .ok()?;
    assert!(out.status.success(), "{renderer:?} failed on {name}");
    // Binary PGM: "P5\n<w> <h>\n255\n" then one byte a pixel.
    let data = out.stdout;
    let mut fields = 0;
    let mut i = 0;
    while fields < 4 {
        while data[i].is_ascii_whitespace() {
            i += 1;
        }
        while !data[i].is_ascii_whitespace() {
            i += 1;
        }
        fields += 1;
    }
    Some(data[i + 1..].to_vec())
}

/// Pixels with ink in either render, and pixels of `a` that differ clearly
/// from every pixel within one of the same place in `b`: text is placed
/// with sub-pixel shifts a filled path does not have.
fn compare(a: &[u8], b: &[u8]) -> (usize, usize) {
    assert_eq!(a.len(), b.len());
    let width = PAGE.width as usize;
    let ink = a
        .iter()
        .zip(b)
        .filter(|(x, y)| **x < 128 || **y < 128)
        .count();
    let near = |i: usize, v: u8| {
        let (x, y) = ((i % width) as isize, (i / width) as isize);
        (-1..=1).any(|dy| {
            (-1..=1).any(|dx| {
                let (nx, ny) = (x + dx, y + dy);
                nx >= 0
                    && ny >= 0
                    && (nx as usize) < width
                    && b.get(ny as usize * width + nx as usize)
                        .is_some_and(|w| w.abs_diff(v) <= 128)
            })
        })
    };
    let differ = a.iter().enumerate().filter(|(i, v)| !near(*i, **v)).count();
    (ink, differ)
}

/// Checks page `page` of `pdf` draws what the outlines draw, in each
/// renderer that is installed.
fn assert_draws_outlines(pdf: &[u8], page: usize, outlines: &[u8], name: &str) {
    for renderer in [Renderer::Poppler, Renderer::Ghostscript] {
        let (Some(text), Some(shape)) = (
            render_with(renderer, pdf, page, &format!("{name}.pdf")),
            render_with(renderer, outlines, 1, &format!("{name}-outlines.pdf")),
        ) else {
            continue;
        };
        let (ink, differ) = compare(&text, &shape);
        assert!(
            ink > 1000,
            "{name} in {renderer:?}: almost nothing drawn ({ink} pixels)"
        );
        assert!(
            differ * 50 < ink,
            "{name} in {renderer:?}: {differ} of {ink} inked pixels differ from the outlines"
        );
    }
}

/// The `/Subtype` of each embedded font program (`FontFile3`).
fn program_subtypes(doc: &Document) -> Vec<String> {
    cid_fonts(doc)
        .iter()
        .filter_map(|(_, _, descriptor)| {
            let Object::Stream(s) = doc.store().resolve(descriptor.get(b"FontFile3")?) else {
                return None;
            };
            let Some(Object::Name(n)) = s.dict.get(b"Subtype") else {
                return None;
            };
            Some(String::from_utf8_lossy(n.as_bytes()).into_owned())
        })
        .collect()
}

fn pdftotext(bytes: &[u8], name: &str) -> Option<String> {
    let path = scratch(name, bytes)?;
    let out = Command::new("pdftotext")
        .arg(&path)
        .arg("-")
        .output()
        .ok()?;
    assert!(out.status.success(), "pdftotext failed on {name}");
    Some(String::from_utf8(out.stdout).unwrap())
}

/// The descendant font dictionaries of the page's fonts, by resource name.
fn cid_fonts(doc: &Document) -> Vec<(String, Dict, Dict)> {
    let page = &doc.pages().unwrap()[0];
    let resources = page.resources.clone().unwrap();
    let fonts = doc
        .store()
        .resolve_dict(resources.get(b"Font").unwrap())
        .unwrap();
    fonts
        .iter()
        .map(|(name, font)| {
            let font = doc.store().resolve_dict(font).unwrap();
            let Some(Object::Array(d)) = font.get(b"DescendantFonts") else {
                panic!("no descendant font");
            };
            let cid = doc.store().resolve_dict(&d[0]).unwrap();
            let descriptor = doc
                .store()
                .resolve_dict(cid.get(b"FontDescriptor").unwrap())
                .unwrap();
            (
                String::from_utf8_lossy(name.as_bytes()).into_owned(),
                cid,
                descriptor,
            )
        })
        .collect()
}

fn base_font(cid: &Dict) -> String {
    let Some(Object::Name(n)) = cid.get(b"BaseFont") else {
        panic!("no BaseFont");
    };
    String::from_utf8_lossy(n.as_bytes()).into_owned()
}

fn bbox(descriptor: &Dict) -> Vec<f64> {
    let Some(Object::Array(a)) = descriptor.get(b"FontBBox") else {
        panic!("no FontBBox");
    };
    a.iter()
        .map(|v| match v {
            Object::Real(r) => *r,
            Object::Int(i) => *i as f64,
            other => panic!("{other:?}"),
        })
        .collect()
}

const JAPANESE: &str = "日本語のテキスト、漢字とかな。";
const LATIN: &str = "Hamburgefonstiv ÉéÀàÖöÑñ";

/// A CID-keyed CFF font whose CIDs are not its glyph IDs (most CJK
/// OpenType fonts) is embedded as bare CFF and written by CID, which
/// poppler and Ghostscript both read; wrapped in OpenType they disagree
/// (D42, D44).
#[test]
fn cjk_cff_fonts_are_written_by_cid() {
    let jp = font("NotoSansJP-Subset.otf");
    let mut w = PdfWriter::new();
    w.add_font(FontRef(0), jp.clone());
    text_page(&mut w, &jp, &[], JAPANESE);
    let pdf = save(w);

    let doc = open(&pdf);
    let fonts = cid_fonts(&doc);
    assert_eq!(fonts.len(), 1);
    let (_, cid, _) = &fonts[0];
    assert!(
        matches!(cid.get(b"Subtype"), Some(Object::Name(n)) if n.as_bytes() == b"CIDFontType0")
    );
    assert!(cid.get(b"CIDToGIDMap").is_none());
    assert_eq!(program_subtypes(&doc), ["CIDFontType0C"]);

    assert_eq!(extracted(&pdf).trim(), JAPANESE);
    if let Some(text) = pdftotext(&pdf, "cjk.pdf") {
        assert_eq!(text.trim(), JAPANESE);
    }
    assert_draws_outlines(&pdf, 1, &outline_page(&jp, &[], JAPANESE), "cjk");
}

#[test]
fn a_variable_font_is_drawn_at_its_position() {
    let vf = font("NotoSansVF-Subset.ttf");
    let bold: &[(&[u8; 4], f32)] = &[(b"wght", 900.0)];
    let narrow_light: &[(&[u8; 4], f32)] = &[(b"wght", 200.0), (b"wdth", 62.5)];
    let mut w = PdfWriter::new();
    w.add_font(FontRef(0), vf.clone());
    text_page(&mut w, &vf, bold, LATIN);
    text_page(&mut w, &vf, narrow_light, LATIN);
    text_page(&mut w, &vf, &[], LATIN);
    let pdf = save(w);

    // Each position is its own static font, named for it.
    let doc = open(&pdf);
    let bases: Vec<String> = cid_fonts(&doc)
        .iter()
        .map(|(_, c, _)| base_font(c))
        .collect();
    assert_eq!(bases.len(), 3);
    assert!(bases.iter().any(|b| b.ends_with("_wght900")), "{bases:?}");
    assert!(
        bases.iter().any(|b| b.ends_with("_wght200_wdth62p5")),
        "{bases:?}"
    );
    assert!(bases.iter().any(|b| !b.contains('_')), "{bases:?}");

    let text = extracted(&pdf);
    assert_eq!(text.matches(LATIN).count(), 3, "{text}");
    if let Some(text) = pdftotext(&pdf, "vf-text.pdf") {
        assert_eq!(text.matches(LATIN).count(), 3, "{text}");
    }
    assert_draws_outlines(&pdf, 1, &outline_page(&vf, bold, LATIN), "vf-bold");
    assert_draws_outlines(
        &pdf,
        2,
        &outline_page(&vf, narrow_light, LATIN),
        "vf-narrow",
    );
    assert_draws_outlines(&pdf, 3, &outline_page(&vf, &[], LATIN), "vf-default");

    // The check tells weights apart: bold is not the default's outlines.
    if let (Some(bold), Some(regular)) = (
        render(&pdf, 1, "vf-check.pdf"),
        render(&outline_page(&vf, &[], LATIN), 1, "vf-check-regular.pdf"),
    ) {
        let (ink, differ) = compare(&bold, &regular);
        assert!(differ * 50 > ink, "bold looks like the default weight");
    }
}

#[test]
fn defaults_and_clamped_positions_share_a_face() {
    let vf = font("NotoSansVF-Subset.ttf");
    let mut w = PdfWriter::new();
    w.add_font(FontRef(0), vf.clone());
    // No coordinates, the defaults written out, and wght past its
    // maximum (900) with wght 900: two faces, not four.
    let mut scene = Scene::with_unit(SceneUnit::Point);
    let mut b = SceneBuilder::new(&mut scene);
    record_font(&mut b, &vf);
    for coords in [
        Vec::new(),
        coords(&vf, &[]),
        coords(&vf, &[(b"wght", 2000.0)]),
        coords(&vf, &[(b"wght", 900.0)]),
    ] {
        let variations = b.intern_variations(&coords).unwrap();
        b.draw_glyphs(
            FontRef(0),
            SIZE,
            at(),
            &black(),
            &[Glyph::new(1, 0.0, 0.0)],
            GlyphOptions {
                variations,
                ..GlyphOptions::default()
            },
            None,
        )
        .unwrap();
    }
    b.finish().unwrap();
    w.add_scene(&scene, PAGE).unwrap();
    let doc = open(&save(w));
    assert_eq!(cid_fonts(&doc).len(), 2);
}

#[test]
fn cff2_fonts_are_embedded_as_cff() {
    let cff2 = font("Cantarell-VF.otf");
    let bold: &[(&[u8; 4], f32)] = &[(b"wght", 700.0)];
    let mut w = PdfWriter::new();
    w.add_font(FontRef(0), cff2.clone());
    text_page(&mut w, &cff2, &[], "Hamburgefonstiv");
    text_page(&mut w, &cff2, bold, "Hamburgefonstiv");
    let pdf = save(w);

    let doc = open(&pdf);
    for (_, cid, descriptor) in cid_fonts(&doc) {
        assert!(
            matches!(cid.get(b"Subtype"), Some(Object::Name(n)) if n.as_bytes() == b"CIDFontType0")
        );
        assert!(descriptor.get(b"FontFile3").is_some());
    }
    // Instanced CFF2 is CID-keyed (CID = glyph ID), so bare CFF too.
    assert_eq!(program_subtypes(&doc), ["CIDFontType0C", "CIDFontType0C"]);
    assert_eq!(extracted(&pdf).matches("Hamburgefonstiv").count(), 2);
    assert_draws_outlines(
        &pdf,
        1,
        &outline_page(&cff2, &[], "Hamburgefonstiv"),
        "cff2",
    );
    assert_draws_outlines(
        &pdf,
        2,
        &outline_page(&cff2, bold, "Hamburgefonstiv"),
        "cff2-bold",
    );
}

/// `FontBBox` is the subset's `head` box: the font's own when it is not
/// instanced, recomputed from the kept glyphs, and so inside it, when it is.
#[test]
fn font_bbox_comes_from_head() {
    for (name, instanced) in [("NotoSansVF-Subset.ttf", false), ("Cantarell-VF.otf", true)] {
        let f = font(name);
        let info = f.info();
        let mut w = PdfWriter::new();
        w.add_font(FontRef(0), f.clone());
        text_page(&mut w, &f, &[], "a");
        let doc = open(&save(w));
        let (_, _, descriptor) = &cid_fonts(&doc)[0];
        let scale = 1000.0 / f64::from(info.units_per_em);
        let own: Vec<f64> = info
            .bounds
            .unwrap()
            .iter()
            .map(|v| (f64::from(*v) * scale).round())
            .collect();
        let b = bbox(descriptor);
        if instanced {
            assert!(b[0] < b[2] && b[1] < b[3], "{name}: {b:?}");
            assert!(
                b[0] >= own[0] && b[1] >= own[1] && b[2] <= own[2] && b[3] <= own[3],
                "{name}: {b:?} outside {own:?}"
            );
        } else {
            assert_eq!(b, own, "{name}");
        }
    }
}

#[test]
fn coordinates_beyond_the_axes_are_refused() {
    let vf = font("NotoSansVF-Subset.ttf");
    let jp = font("NotoSansJP-Subset.otf");
    for (font, coords) in [(vf, vec![100.0, 400.0, 1.0]), (jp, vec![400.0])] {
        let mut w = PdfWriter::new();
        w.add_font(FontRef(0), font.clone());
        let mut scene = Scene::with_unit(SceneUnit::Point);
        let mut b = SceneBuilder::new(&mut scene);
        record_font(&mut b, &font);
        let variations = b.intern_variations(&coords).unwrap();
        b.draw_glyphs(
            FontRef(0),
            SIZE,
            at(),
            &black(),
            &[Glyph::new(1, 0.0, 0.0)],
            GlyphOptions {
                variations,
                ..GlyphOptions::default()
            },
            None,
        )
        .unwrap();
        b.finish().unwrap();
        assert!(matches!(
            w.add_scene(&scene, PAGE),
            Err(Error::InvalidVariations(FontRef(0)))
        ));
    }
}

#[test]
fn instanced_fonts_are_deterministic() {
    let vf = font("NotoSansVF-Subset.ttf");
    let build = || {
        let mut w = PdfWriter::new();
        w.add_font(FontRef(0), vf.clone());
        text_page(&mut w, &vf, &[(b"wght", 650.0)], LATIN);
        save(w)
    };
    assert_eq!(build(), build());
}
