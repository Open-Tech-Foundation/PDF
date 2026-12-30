//! Creation end to end: text shaped and laid out by otf-fonts, drawn into a
//! 2D-Engine scene, written by otf-pdf-write, saved, reopened, and read
//! back with otf-pdf's own extractor (and poppler's when installed).
#![allow(clippy::unwrap_used, clippy::indexing_slicing, clippy::panic)]

use std::process::Command;

use otf_fonts::{Font, LayoutOptions, Shaper, Variations, layout};
use otf_pdf_doc::{Document, SaveOptions};
use otf_pdf_syntax::{Object, OpenOptions};
use otf_pdf_text::TextExtractor;
use otf_pdf_write::color::{Cmyk, Color};
use otf_pdf_write::geom::{Affine, Path, Point, Rect, Size, Vec2};
use otf_pdf_write::scene::{
    ContentTag, DrawOptions, FillRule, FontIdentity, FontRef, Glyph, GlyphOptions, OverprintMode,
    Paint, PaintColor, Scene, SceneBuilder, SceneUnit, SourceText, StrokeStyle,
};
use otf_pdf_write::{Error, PdfWriter};

const LATIN: usize = 0;
const TAMIL: usize = 1;
const ARABIC: usize = 2;

/// Bundled Noto Sans, then Tamil and Arabic from the corpus, in the order
/// of `LATIN`, `TAMIL` and `ARABIC`.
fn bundled() -> Vec<Font> {
    vec![
        Font::from_bytes(otf_fonts_bundled::FONTS[0].data.into(), 0).unwrap(),
        corpus("NotoSansTamil-Regular.ttf"),
        corpus("NotoSansArabic-Regular.ttf"),
    ]
}

/// A corpus font by file name.
fn corpus(name: &str) -> Font {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../corpus/fonts")
        .join(name);
    Font::from_bytes(std::fs::read(path).unwrap().into(), 0).unwrap()
}

/// Records each of `fonts` under the handle it is given to the writer as
/// (2D-Engine D-97): handle `i` is `fonts[i]`.
fn record_fonts(b: &mut SceneBuilder<'_>, fonts: &[Font]) {
    for (i, font) in fonts.iter().enumerate() {
        b.add_font(
            FontRef(i as u32),
            FontIdentity::new(font.fingerprint(), font.index()),
        )
        .unwrap();
    }
}

fn writer(fonts: &[Font]) -> PdfWriter {
    let mut w = PdfWriter::new();
    for (i, font) in fonts.iter().enumerate() {
        w.add_font(FontRef(i as u32), font.clone());
    }
    w
}

#[allow(clippy::too_many_arguments)]
/// Lays `text` out with `stack` (indices into `fonts`) and draws every run
/// into `b` at `origin`, with its source text and clusters.
fn draw_text(
    b: &mut SceneBuilder<'_>,
    fonts: &[Font],
    stack: &[usize],
    text: &str,
    size: f32,
    width: f32,
    origin: (f64, f64),
    paint: &Paint,
) {
    let shapers: Vec<Shaper> = stack
        .iter()
        .map(|i| Shaper::new(&fonts[*i], &Variations::new()).unwrap())
        .collect();
    let laid = layout(&shapers, text, &LayoutOptions::new(size).width(width)).unwrap();
    assert!(
        laid.missing.is_empty(),
        "uncovered text: {:?}",
        laid.missing
    );
    let at = Affine::translate(Vec2::new(origin.0, origin.1));
    for line in &laid.lines {
        for run in &line.runs {
            if run.ellipsis || run.glyphs.is_empty() {
                continue;
            }
            let source = &text[run.range.clone()];
            let glyphs: Vec<Glyph> = run
                .glyphs
                .iter()
                .map(|g| Glyph {
                    id: g.id.0,
                    x: g.x,
                    y: g.y,
                })
                .collect();
            let clusters: Vec<u32> = run
                .glyphs
                .iter()
                .map(|g| g.cluster - run.range.start as u32)
                .collect();
            b.draw_glyphs(
                FontRef(stack[run.font] as u32),
                size,
                at,
                paint,
                &glyphs,
                GlyphOptions::default(),
                Some(SourceText::with_clusters(source, &clusters)),
            )
            .unwrap();
        }
    }
}

fn rect(x: f64, y: f64, w: f64, h: f64) -> Path {
    let mut b = Path::builder();
    b.rect(Rect::new(x, y, x + w, y + h));
    b.finish()
}

fn save(w: PdfWriter) -> Vec<u8> {
    w.finish().unwrap().save(&SaveOptions::default()).unwrap()
}

fn open(bytes: &[u8]) -> Document {
    Document::open(bytes.to_vec(), OpenOptions::default()).unwrap()
}

fn extracted(bytes: &[u8]) -> String {
    let doc = open(bytes);
    TextExtractor::new(&doc).text().unwrap()
}

fn no_space(s: &str) -> String {
    s.chars().filter(|c| !c.is_whitespace()).collect()
}

/// Text through poppler's `pdftotext`, if it is installed.
fn pdftotext(bytes: &[u8], name: &str) -> Option<String> {
    let dir = std::env::temp_dir().join("otf-pdf-write-tests");
    std::fs::create_dir_all(&dir).ok()?;
    let path = dir.join(name);
    std::fs::write(&path, bytes).ok()?;
    let out = Command::new("pdftotext")
        .arg(&path)
        .arg("-")
        .output()
        .ok()?;
    assert!(out.status.success(), "pdftotext failed on {name}");
    Some(String::from_utf8(out.stdout).unwrap())
}

const INVOICE: &str = "Invoice 1042 — வணக்கம். Thank you for your order — நன்றி. \
                       Payment is due in 30 days: தயவுசெய்து செலுத்தவும்.";

fn invoice() -> Vec<u8> {
    let fonts = bundled();
    let mut scene = Scene::with_unit(SceneUnit::Millimeter);
    let mut b = SceneBuilder::new(&mut scene);
    record_fonts(&mut b, &fonts);
    // A header band in CMYK, a dashed rule, then the text.
    b.fill(
        FillRule::NonZero,
        Affine::IDENTITY,
        &Paint::solid(Cmyk::new(0.8, 0.3, 0.0, 0.1)),
        &rect(0.0, 0.0, 210.0, 25.0),
    )
    .unwrap();
    let mut style = StrokeStyle::new(0.3);
    style.dash = Some(otf_pdf_write::scene::Dash::new(&[2.0, 1.0], 0.0));
    let mut rule = Path::builder();
    rule.move_to(Point::new(15.0, 40.0));
    rule.line_to(Point::new(195.0, 40.0));
    let rule = rule.finish();
    b.stroke(&style, Affine::IDENTITY, &Paint::hex(0x333333ff), &rule)
        .unwrap();
    draw_text(
        &mut b,
        &fonts,
        &[LATIN, TAMIL],
        INVOICE,
        5.0,
        170.0,
        (20.0, 50.0),
        &Paint::solid(Cmyk::new(0.0, 0.0, 0.0, 1.0)),
    );
    b.finish().unwrap();
    let mut w = writer(&fonts);
    w.add_scene(&scene, Size::new(210.0, 297.0)).unwrap();
    save(w)
}

#[test]
fn tamil_and_english_invoice_extracts_exactly() {
    let bytes = invoice();
    let doc = open(&bytes);
    assert_eq!(doc.page_count().unwrap(), 1);
    let page = &doc.pages().unwrap()[0];
    // A4 in points.
    assert!((page.media_box.urx - 595.2756).abs() < 1e-3);
    assert!((page.media_box.ury - 841.8898).abs() < 1e-3);
    assert_eq!(no_space(&extracted(&bytes)), no_space(INVOICE));
    if let Some(text) = pdftotext(&bytes, "invoice.pdf") {
        assert_eq!(no_space(&text), no_space(INVOICE));
    }
}

#[test]
fn fonts_are_embedded_subset_type0_fonts() {
    let bytes = invoice();
    let doc = open(&bytes);
    let store = doc.store();
    let mut type0 = Vec::new();
    for id in store.object_ids() {
        if let Object::Dict(d) = &*store.get(id).unwrap()
            && d.get(b"Subtype") == Some(&Object::Name("Type0".into()))
        {
            type0.push(d.clone());
        }
    }
    assert_eq!(type0.len(), 2, "Latin and Tamil, each once");
    for font in &type0 {
        let Some(Object::Name(base)) = font.get(b"BaseFont") else {
            panic!("no BaseFont");
        };
        let base = String::from_utf8_lossy(base.as_bytes()).into_owned();
        assert_eq!(base.as_bytes()[6], b'+', "subset tag: {base}");
        assert!(font.get(b"ToUnicode").is_some());
        let Some(Object::Array(kids)) = font.get(b"DescendantFonts") else {
            panic!("no DescendantFonts");
        };
        let cid = store.resolve_dict(&kids[0]).unwrap();
        let descriptor = store
            .resolve_dict(cid.get(b"FontDescriptor").unwrap())
            .unwrap();
        assert!(descriptor.get(b"FontFile2").is_some());
        // A subset, far smaller than the bundled font.
        let Object::Stream(file) = store.resolve(descriptor.get(b"FontFile2").unwrap()) else {
            panic!("no font file");
        };
        let data = store.decode_stream(&file).unwrap().data;
        assert!(data.len() < 100_000, "{} bytes", data.len());
    }
}

#[test]
fn output_is_deterministic() {
    assert_eq!(invoice(), invoice());
}

/// A one-page PDF of `text` set with `stack`, 14 pt, on a 400 × 200 page.
fn one_line(text: &str, stack: &[usize]) -> Vec<u8> {
    let fonts = bundled();
    let mut scene = Scene::with_unit(SceneUnit::Point);
    let mut b = SceneBuilder::new(&mut scene);
    record_fonts(&mut b, &fonts);
    draw_text(
        &mut b,
        &fonts,
        stack,
        text,
        14.0,
        360.0,
        (20.0, 60.0),
        &Paint::hex(0x000000ff),
    );
    b.finish().unwrap();
    let mut w = writer(&fonts);
    w.add_scene(&scene, Size::new(400.0, 200.0)).unwrap();
    save(w)
}

#[test]
fn arabic_extracts_in_logical_order() {
    // Drawn in visual order with ToUnicode per glyph; both extractors
    // reorder it with the bidi algorithm.
    for (name, text, stack) in [
        ("arabic.pdf", "مرحبا بالعالم", &[ARABIC][..]),
        (
            "arabic-digits.pdf",
            "المجموع 42 دينار",
            &[ARABIC, LATIN][..],
        ),
        (
            "arabic-latin.pdf",
            "Order رقم الطلب confirmed",
            &[LATIN, ARABIC][..],
        ),
    ] {
        let bytes = one_line(text, stack);
        assert_eq!(extracted(&bytes).trim(), text, "{name}: ours");
        if let Some(out) = pdftotext(&bytes, name) {
            // poppler marks right-to-left lines with embedding controls.
            let out: String = out
                .chars()
                .filter(|c| !matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
                .collect();
            // poppler also places the spaces around numbers in a
            // right-to-left line by rules of its own; the letters and their
            // order must match.
            assert_eq!(no_space(&out), no_space(text), "{name}: pdftotext");
        }
    }
}

#[test]
fn right_to_left_runs_are_drawn_left_to_right() {
    let bytes = one_line("مرحبا بالعالم", &[ARABIC]);
    let ops = content(&bytes);
    // No whole-run replacement: single clusters at most.
    assert!(!ops.contains("ActualText <feff0645063106"), "{ops}");
}

#[test]
fn marks_carry_no_text_and_follow_their_base() {
    // Vowel marks (kasra, sukun) cluster with their letters; the dots of
    // ن and ي are separate glyphs in Noto Sans Arabic.
    for text in ["بِسْمِ", "دينار"] {
        let bytes = one_line(text, &[ARABIC]);
        assert_eq!(extracted(&bytes).trim(), text);
        // The kasra is in the font's cmap: it is drawn with an empty
        // replacement, not left to the cmap fallback.
        if text == "بِسْمِ" {
            assert!(
                content(&bytes).contains("/ActualText <>")
                    || content(&bytes).contains("/ActualText ()")
            );
        }
    }
    // poppler reverses the letters inside a multi-letter unit of a
    // right-to-left line (here a letter and its vowel sign), so only the
    // dotted letters are compared through it (D37).
    if let Some(out) = pdftotext(&one_line("دينار", &[ARABIC]), "marks.pdf") {
        let out: String = out
            .chars()
            .filter(|c| !matches!(c, '\u{202a}'..='\u{202e}'))
            .collect();
        assert_eq!(no_space(&out), "دينار");
    }
}

#[test]
fn several_pages_share_one_embedded_font() {
    let fonts = bundled();
    let mut w = writer(&fonts);
    for word in ["One", "Two", "Three"] {
        let mut scene = Scene::with_unit(SceneUnit::Point);
        let mut b = SceneBuilder::new(&mut scene);
        record_fonts(&mut b, &fonts);
        draw_text(
            &mut b,
            &fonts,
            &[LATIN],
            word,
            12.0,
            200.0,
            (10.0, 10.0),
            &Paint::hex(0x000000ff),
        );
        b.finish().unwrap();
        w.add_scene(&scene, Size::new(200.0, 100.0)).unwrap();
    }
    assert_eq!(w.page_count(), 3);
    let bytes = save(w);
    let doc = open(&bytes);
    let ex = TextExtractor::new(&doc);
    let pages: Vec<String> = (0..3)
        .map(|i| {
            no_space(
                &ex.page(i)
                    .unwrap()
                    .lines
                    .iter()
                    .map(|l| l.text.clone())
                    .collect::<String>(),
            )
        })
        .collect();
    assert_eq!(pages, ["One", "Two", "Three"]);
    let fonts = String::from_utf8_lossy(&bytes).matches("/Type0").count()
        + count_type0_in_object_streams(&doc);
    assert!(fonts >= 1);
    assert_eq!(count_type0_in_object_streams(&doc), 1);
}

fn count_type0_in_object_streams(doc: &Document) -> usize {
    let store = doc.store();
    store
        .object_ids()
        .into_iter()
        .filter(|id| {
            matches!(&*store.get(*id).unwrap(),
                Object::Dict(d) if d.get(b"Subtype") == Some(&Object::Name("Type0".into())))
        })
        .count()
}

/// The first page's content stream, decoded.
fn content(bytes: &[u8]) -> String {
    let doc = open(bytes);
    let page = &doc.pages().unwrap()[0];
    let Object::Stream(s) = doc.store().resolve(page.dict.get(b"Contents").unwrap()) else {
        panic!("no content");
    };
    String::from_utf8_lossy(&doc.store().decode_stream(&s).unwrap().data).into_owned()
}

fn one_page(build: impl FnOnce(&mut SceneBuilder<'_>)) -> Result<Vec<u8>, Error> {
    let mut scene = Scene::with_unit(SceneUnit::Point);
    let mut b = SceneBuilder::new(&mut scene);
    record_fonts(&mut b, &bundled());
    build(&mut b);
    b.finish().unwrap();
    let mut w = writer(&bundled());
    w.add_scene(&scene, Size::new(100.0, 100.0))?;
    Ok(w.finish()?.save(&SaveOptions::default()).unwrap())
}

#[test]
fn colours_alpha_and_overprint() {
    let bytes = one_page(|b| {
        let square = rect(10.0, 10.0, 20.0, 20.0);
        b.fill(
            FillRule::NonZero,
            Affine::IDENTITY,
            &Paint::hex(0xff000080),
            &square,
        )
        .unwrap();
        let gold = b.spot("Gold").unwrap();
        let spot = PaintColor::Spot {
            spot: gold,
            tint: 0.5,
            alternate: Cmyk::new(0.0, 0.1, 0.4, 0.05).into(),
        };
        b.fill_with(
            FillRule::EvenOdd,
            Affine::IDENTITY,
            &Paint::Solid(spot),
            &square,
            &DrawOptions::overprint(OverprintMode::Nonzero),
        )
        .unwrap();
    })
    .unwrap();
    let ops = content(&bytes);
    assert!(ops.contains("1 0 0 rg"), "{ops}");
    assert!(ops.contains(" scn"), "{ops}");
    assert!(ops.contains("f*"), "{ops}");
    let doc = open(&bytes);
    let res = doc
        .store()
        .resolve_dict(doc.pages().unwrap()[0].dict.get(b"Resources").unwrap())
        .unwrap();
    let states = doc
        .store()
        .resolve_dict(res.get(b"ExtGState").unwrap())
        .unwrap();
    let mut alpha = false;
    let mut overprint = false;
    for (_, state) in states.iter() {
        let state = doc.store().resolve_dict(state).unwrap();
        if let Some(Object::Real(a)) = state.get(b"ca") {
            alpha |= (*a - 0.5).abs() < 0.01;
        }
        overprint |= state.get(b"op") == Some(&Object::Bool(true))
            && state.get(b"OPM") == Some(&Object::Int(1));
    }
    assert!(alpha && overprint);
    let spaces = doc
        .store()
        .resolve_dict(res.get(b"ColorSpace").unwrap())
        .unwrap();
    let (_, cs) = spaces.iter().next().unwrap();
    let Object::Array(cs) = doc.store().resolve(cs) else {
        panic!("not an array");
    };
    assert_eq!(cs[1], Object::Name("Gold".into()));
}

#[test]
fn linear_light_colours_are_written_as_srgb() {
    // The scene is linear-light; PDF device RGB and gray are sRGB-encoded.
    // 0x1e66f5 is (30, 102, 245) in sRGB and 0x333333 is 51.
    let bytes = one_page(|b| {
        b.fill(
            FillRule::NonZero,
            Affine::IDENTITY,
            &Paint::hex(0x1e66f5ff),
            &rect(0.0, 0.0, 10.0, 10.0),
        )
        .unwrap();
        b.fill(
            FillRule::NonZero,
            Affine::IDENTITY,
            &Paint::hex(0x333333ff),
            &rect(0.0, 10.0, 10.0, 20.0),
        )
        .unwrap();
    })
    .unwrap();
    let ops = content(&bytes);
    let operands = |suffix: &str| -> Vec<f64> {
        let line = ops
            .lines()
            .find(|line| line.ends_with(suffix))
            .unwrap_or_else(|| panic!("no {suffix:?} in {ops}"));
        line.split_whitespace()
            .filter_map(|v| v.parse().ok())
            .collect()
    };
    let blue = operands(" rg");
    for (actual, expected) in blue
        .iter()
        .zip([30.0 / 255.0, 102.0 / 255.0, 245.0 / 255.0])
    {
        assert!(
            (actual - expected).abs() < 1e-4,
            "{blue:?} is not sRGB #1e66f5"
        );
    }
    let grey = operands(" g");
    assert!(
        (grey[0] - 51.0 / 255.0).abs() < 1e-4,
        "{grey:?} is not sRGB #333333"
    );
}

#[test]
fn layers_clip_and_group() {
    let bytes = one_page(|b| {
        let clip = rect(0.0, 0.0, 50.0, 50.0);
        b.push_layer(Default::default(), 1.0, Affine::IDENTITY, Some(&clip))
            .unwrap();
        b.push_layer(Default::default(), 0.5, Affine::IDENTITY, None)
            .unwrap();
        b.fill(
            FillRule::NonZero,
            Affine::IDENTITY,
            &Paint::hex(0x0000ffff),
            &rect(5.0, 5.0, 60.0, 60.0),
        )
        .unwrap();
        b.pop_layer().unwrap();
        b.pop_layer().unwrap();
    })
    .unwrap();
    let ops = content(&bytes);
    assert!(ops.contains("re\nW\nn"), "{ops}");
    assert!(ops.contains("Do"), "{ops}");
    let doc = open(&bytes);
    let res = doc
        .store()
        .resolve_dict(doc.pages().unwrap()[0].dict.get(b"Resources").unwrap())
        .unwrap();
    let xobjects = doc
        .store()
        .resolve_dict(res.get(b"XObject").unwrap())
        .unwrap();
    let (_, form) = xobjects.iter().next().unwrap();
    let Object::Stream(form) = doc.store().resolve(form) else {
        panic!("not a stream");
    };
    let group = doc
        .store()
        .resolve_dict(form.dict.get(b"Group").unwrap())
        .unwrap();
    assert_eq!(group.get(b"S"), Some(&Object::Name("Transparency".into())));
}

#[test]
fn tags_become_marked_content() {
    let bytes = one_page(|b| {
        b.push_tag(&ContentTag {
            role: Some("Figure"),
            id: None,
            alt: Some("A blue square"),
            lang: None,
        })
        .unwrap();
        b.fill(
            FillRule::NonZero,
            Affine::IDENTITY,
            &Paint::hex(0x0000ffff),
            &rect(5.0, 5.0, 10.0, 10.0),
        )
        .unwrap();
        b.pop_tag().unwrap();
    })
    .unwrap();
    let ops = content(&bytes);
    assert!(ops.contains("/Figure <<"), "{ops}");
    assert!(ops.contains("BDC") && ops.contains("EMC"), "{ops}");
}

#[test]
fn stroke_styles() {
    let bytes = one_page(|b| {
        let mut style = StrokeStyle::new(2.0);
        style.join = otf_pdf_write::scene::Join::Miter { limit: 4.0 };
        style.start_cap = otf_pdf_write::scene::Cap::Round;
        style.end_cap = otf_pdf_write::scene::Cap::Round;
        let mut p = Path::builder();
        p.move_to(Point::new(10.0, 10.0));
        p.quad_to(Point::new(50.0, 90.0), Point::new(90.0, 10.0));
        let p = p.finish();
        b.stroke(&style, Affine::scale(0.5), &Paint::hex(0x00ff00ff), &p)
            .unwrap();
    })
    .unwrap();
    let ops = content(&bytes);
    for needle in [
        "2 w",
        "1 J",
        "0 j",
        "4 M",
        "0.5 0 0 0.5 0 0 cm",
        " c\n",
        "S",
    ] {
        assert!(ops.contains(needle), "{needle} missing in {ops}");
    }
}

#[test]
fn refuses_what_it_cannot_write() {
    // Logical units have no size on paper.
    let scene = Scene::with_unit(SceneUnit::Logical);
    let mut w = PdfWriter::new();
    assert!(matches!(
        w.add_scene(&scene, Size::new(10.0, 10.0)),
        Err(Error::UnitRequired)
    ));
    // A page must have a size.
    let scene = Scene::with_unit(SceneUnit::Point);
    assert!(matches!(
        w.add_scene(&scene, Size::new(0.0, 10.0)),
        Err(Error::InvalidPageSize)
    ));
    assert!(matches!(
        w.add_scene(&scene, Size::new(f64::NAN, 10.0)),
        Err(Error::InvalidPageSize)
    ));
    // A repeating radial gradient whose focal point is outside its circle
    // (a cone) has no period to repeat over the page.
    let err = one_page(|b| {
        let stops = b
            .intern_stops(&[
                otf_pdf_write::scene::ColorStop::new(0.0, Color::from_rgba8_hex(0x000000ff)),
                otf_pdf_write::scene::ColorStop::new(1.0, Color::from_rgba8_hex(0xffffffff)),
            ])
            .unwrap();
        let paint = Paint::RadialGradient {
            center: Point::new(50.0, 50.0),
            radius: 5.0,
            focal: Some(Point::new(0.0, 0.0)),
            stops,
            extend: otf_pdf_write::scene::Extend::Repeat,
        };
        b.fill(
            FillRule::NonZero,
            Affine::IDENTITY,
            &paint,
            &rect(0.0, 0.0, 10.0, 10.0),
        )
        .unwrap();
    });
    assert!(matches!(err, Err(Error::Unsupported(_))), "{err:?}");
    // PDF has no shading that sweeps around a point: refused by name.
    let err = one_page(|b| {
        let stops = b
            .intern_stops(&[
                otf_pdf_write::scene::ColorStop::new(0.0, Color::from_rgba8_hex(0x000000ff)),
                otf_pdf_write::scene::ColorStop::new(1.0, Color::from_rgba8_hex(0xffffffff)),
            ])
            .unwrap();
        let paint = Paint::ConicGradient {
            center: Point::new(5.0, 5.0),
            start_angle: 0.0,
            turns: (0.0, 1.0),
            stops,
            extend: otf_pdf_write::scene::Extend::Pad,
        };
        b.fill(
            FillRule::NonZero,
            Affine::IDENTITY,
            &paint,
            &rect(0.0, 0.0, 10.0, 10.0),
        )
        .unwrap();
    });
    assert!(
        matches!(err, Err(Error::Unsupported(what)) if what == "conic gradients"),
        "{err:?}"
    );
    // A glyph run whose font the scene records but the writer was not given.
    let mut scene = Scene::with_unit(SceneUnit::Point);
    let mut b = SceneBuilder::new(&mut scene);
    let latin = &bundled()[LATIN];
    b.add_font(
        FontRef(9),
        FontIdentity::new(latin.fingerprint(), latin.index()),
    )
    .unwrap();
    b.draw_glyphs(
        FontRef(9),
        10.0,
        Affine::IDENTITY,
        &Paint::hex(0x000000ff),
        &[Glyph {
            id: 1,
            x: 0.0,
            y: 0.0,
        }],
        GlyphOptions::default(),
        None,
    )
    .unwrap();
    b.finish().unwrap();
    let mut w = PdfWriter::new();
    assert!(matches!(
        w.add_scene(&scene, Size::new(10.0, 10.0)),
        Err(Error::MissingFont(FontRef(9)))
    ));
}

#[test]
fn an_empty_scene_is_a_blank_page() {
    let bytes = one_page(|_| {}).unwrap();
    let doc = open(&bytes);
    assert_eq!(doc.page_count().unwrap(), 1);
    assert_eq!(extracted(&bytes).trim(), "");
}

#[test]
fn a_created_document_takes_its_language() {
    let mut scene = Scene::with_unit(SceneUnit::Millimeter);
    let mut b = SceneBuilder::new(&mut scene);
    b.fill(
        FillRule::NonZero,
        Affine::IDENTITY,
        &Paint::hex(0x336699ff),
        &rect(10.0, 10.0, 50.0, 20.0),
    )
    .unwrap();
    b.finish().unwrap();
    let mut w = PdfWriter::new();
    w.add_scene(&scene, Size::new(210.0, 297.0)).unwrap();
    let mut doc = w.finish().unwrap();
    // The writer sets no language of its own.
    assert_eq!(doc.lang(), None);
    assert!(doc.set_lang(Some("en_GB")).is_err());
    doc.set_lang(Some("ta-IN")).unwrap();
    let bytes = doc.save(&SaveOptions::default()).unwrap();
    let again = open(&bytes);
    assert_eq!(again.lang().as_deref(), Some("ta-IN"));
    assert!(matches!(
        again.catalog().get(b"Lang"),
        Some(Object::String(_))
    ));
    assert_eq!(again.page_count().unwrap(), 1);
}

/// A scene drawing glyph 1 at 10 pt with each of the handles `fonts`
/// gives, recording `fonts[i]` as handle `i`.
fn scene_with_fonts(fonts: &[Font]) -> Scene {
    let mut scene = Scene::with_unit(SceneUnit::Point);
    let mut b = SceneBuilder::new(&mut scene);
    record_fonts(&mut b, fonts);
    for i in 0..fonts.len() {
        b.draw_glyphs(
            FontRef(i as u32),
            10.0,
            Affine::translate(Vec2::new(10.0, 20.0 + 15.0 * i as f64)),
            &Paint::hex(0x000000ff),
            &[Glyph {
                id: 1,
                x: 0.0,
                y: 0.0,
            }],
            GlyphOptions::default(),
            None,
        )
        .unwrap();
    }
    b.finish().unwrap();
    scene
}

fn identity(font: &Font) -> FontIdentity {
    FontIdentity::new(font.fingerprint(), font.index())
}

#[test]
fn fonts_given_in_another_order_are_refused() {
    let fonts = bundled();
    let (latin, tamil) = (&fonts[LATIN], &fonts[TAMIL]);
    let scene = scene_with_fonts(&[latin.clone(), tamil.clone()]);
    // The writer gets the same two fonts, swapped.
    let mut w = writer(&[tamil.clone(), latin.clone()]);
    let err = w.add_scene(&scene, Size::new(100.0, 100.0)).unwrap_err();
    assert_eq!(
        err.to_string(),
        "font 0 is not the face the scene was built with"
    );
    let Error::FontMismatch {
        font,
        expected,
        found,
    } = err
    else {
        panic!("{err:?}");
    };
    assert_eq!(font, FontRef(0));
    assert_eq!(expected, Some(identity(latin)));
    assert_eq!(found, identity(tamil));
    // Nothing of the refused scene was written.
    assert_eq!(w.page_count(), 0);
    // Given the right fonts, the same writer writes it, and only its page.
    w.add_font(FontRef(0), latin.clone());
    w.add_font(FontRef(1), tamil.clone());
    w.add_scene(&scene, Size::new(100.0, 100.0)).unwrap();
    assert_eq!(w.page_count(), 1);
    assert_eq!(open(&save(w)).page_count().unwrap(), 1);
}

#[test]
fn a_font_from_another_file_is_refused_even_with_the_same_handle() {
    let fonts = bundled();
    let scene = scene_with_fonts(&fonts[..1]);
    let mut w = PdfWriter::new();
    w.add_font(FontRef(0), fonts[ARABIC].clone());
    assert!(matches!(
        w.add_scene(&scene, Size::new(100.0, 100.0)),
        Err(Error::FontMismatch {
            font: FontRef(0),
            expected: Some(_),
            ..
        })
    ));
}

#[test]
fn the_same_face_loaded_again_is_accepted() {
    // The fingerprint is of the file's bytes, so a second load of the same
    // file is the same face.
    let first = bundled();
    let again = bundled();
    let scene = scene_with_fonts(&first);
    let mut w = writer(&again);
    w.add_scene(&scene, Size::new(100.0, 100.0)).unwrap();
    assert_eq!(open(&save(w)).page_count().unwrap(), 1);
}

#[test]
fn a_run_whose_face_the_scene_does_not_record_is_refused() {
    // Only the low-level encoder can leave a run without a record;
    // `SceneBuilder` refuses it with `UnknownFont`.
    let fonts = bundled();
    let mut scene = Scene::with_unit(SceneUnit::Point);
    let run = scene.encode_glyph_run(
        FontRef(0),
        10.0,
        &[Glyph {
            id: 1,
            x: 0.0,
            y: 0.0,
        }],
        &GlyphOptions::default(),
        None,
    );
    let transform = scene.encode_transform(Affine::IDENTITY);
    let paint = scene.encode_paint(&Paint::hex(0x000000ff));
    scene.encode_glyphs(run, transform, paint);
    let mut w = writer(&fonts[..1]);
    let err = w.add_scene(&scene, Size::new(100.0, 100.0)).unwrap_err();
    assert_eq!(err.to_string(), "the scene records no face for font 0");
    assert!(matches!(
        err,
        Error::FontMismatch {
            font: FontRef(0),
            expected: None,
            ..
        }
    ));
}

#[test]
fn a_scene_builder_refuses_a_run_naming_an_unrecorded_font() {
    // What the examples and tests guard against by recording their fonts.
    let mut scene = Scene::with_unit(SceneUnit::Point);
    let mut b = SceneBuilder::new(&mut scene);
    let err = b
        .draw_glyphs(
            FontRef(0),
            10.0,
            Affine::IDENTITY,
            &Paint::hex(0x000000ff),
            &[Glyph {
                id: 1,
                x: 0.0,
                y: 0.0,
            }],
            GlyphOptions::default(),
            None,
        )
        .unwrap_err();
    assert!(matches!(
        err,
        otf_pdf_write::scene::EncodeError::UnknownFont(FontRef(0))
    ));
}
