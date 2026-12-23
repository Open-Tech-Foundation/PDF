//! A tagged two-page report in Tamil and English with everything the writer
//! draws and tags, for the conformance tests (`ua.rs`, `pdfa.rs`).
#![allow(
    dead_code,
    clippy::unwrap_used,
    clippy::indexing_slicing,
    clippy::panic
)]

use std::path::PathBuf;

use otf_fonts::{Font, LayoutOptions, Shaper, Variations, layout};
use otf_pdf_doc::{Document, SaveOptions};
use otf_pdf_syntax::OpenOptions;
use otf_pdf_write::color::{BlendMode, BlendSpace, Color};
use otf_pdf_write::geom::{Affine, Path, Point, Rect, RectRadii, Size, Vec2};
use otf_pdf_write::scene::{
    BoxShadow, ColorStop, ContentTag, DropShadow, Extend, FillRule, FontIdentity, FontRef, Glyph,
    GlyphOptions, ImageRef, LayerOptions, MaskKind, Paint, Sampling, Scene, SceneBuilder,
    SceneUnit, SourceText, StrokeStyle, TextRenderMode, TextRun, Tiling, TransformRef,
};
use otf_pdf_write::{Error, Info, PdfWriter, TableScope, TagAttributes, Target, ViewerPreferences};

pub const PAGE: Size = Size {
    width: 420.0,
    height: 595.0,
};

/// Bundled Noto Sans and the corpus' Tamil face.
pub fn fonts() -> Vec<Font> {
    let tamil = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../corpus/fonts/NotoSansTamil-Regular.ttf");
    vec![
        Font::from_bytes(otf_fonts_bundled::FONTS[0].data.into(), 0).unwrap(),
        Font::from_bytes(std::fs::read(tamil).unwrap().into(), 0).unwrap(),
    ]
}

/// A writer to the profiles `set` sets, with everything they want of the
/// document itself.
pub fn writer(set: impl FnOnce(&mut PdfWriter)) -> PdfWriter {
    let mut w = PdfWriter::new();
    set(&mut w);
    for (i, font) in fonts().into_iter().enumerate() {
        w.add_font(FontRef(i as u32), font);
    }
    w.set_info(Info {
        title: Some("Annual report — ஆண்டு அறிக்கை".into()),
        author: Some("Open Tech".into()),
        ..Info::default()
    });
    w.set_lang("en-GB").unwrap();
    w.set_viewer_preferences(titled()).unwrap();
    w
}

pub fn titled() -> ViewerPreferences {
    let mut prefs = ViewerPreferences::default();
    prefs.display_doc_title = true;
    prefs
}

pub fn page(w: &mut PdfWriter, draw: impl FnOnce(&mut SceneBuilder<'_>)) -> Result<(), Error> {
    let mut scene = Scene::with_unit(SceneUnit::Point);
    let mut b = SceneBuilder::new(&mut scene);
    b.set_blend_space(BlendSpace::Srgb).unwrap();
    for (i, font) in fonts().iter().enumerate() {
        b.add_font(
            FontRef(i as u32),
            FontIdentity::new(font.fingerprint(), font.index()),
        )
        .unwrap();
    }
    draw(&mut b);
    b.finish().unwrap();
    w.add_scene(&scene, PAGE)
}

/// Shapes `text` in both faces and draws it at `x`, `y` (its top).
pub fn text(b: &mut SceneBuilder<'_>, size: f32, x: f64, y: f64, text: &str) {
    let fonts = fonts();
    let shapers: Vec<Shaper> = fonts
        .iter()
        .map(|f| Shaper::new(f, &Variations::new()).unwrap())
        .collect();
    let laid = layout(&shapers, text, &LayoutOptions::new(size).width(360.0)).unwrap();
    assert!(laid.missing.is_empty(), "{:?}", laid.missing);
    for run in laid.lines.iter().flat_map(|l| &l.runs) {
        if run.glyphs.is_empty() {
            continue;
        }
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
            FontRef(run.font as u32),
            size,
            Affine::translate(Vec2::new(x, y)),
            &Paint::hex(0x111111ff),
            &glyphs,
            GlyphOptions::default(),
            Some(SourceText::with_clusters(
                &text[run.range.clone()],
                &clusters,
            )),
        )
        .unwrap();
    }
}

pub fn path(r: Rect) -> Path {
    let mut p = Path::builder();
    p.rect(r);
    p.finish()
}

pub fn fill(b: &mut SceneBuilder<'_>, r: Rect, color: u32) {
    b.fill(
        FillRule::NonZero,
        Affine::IDENTITY,
        &Paint::hex(color),
        &path(r),
    )
    .unwrap();
}

pub fn tag<'t>(role: &'t str, id: &'t str) -> ContentTag<'t> {
    ContentTag {
        id: (!id.is_empty()).then_some(id),
        ..ContentTag::role(role)
    }
}

pub fn tagged(
    b: &mut SceneBuilder<'_>,
    t: ContentTag<'_>,
    draw: impl FnOnce(&mut SceneBuilder<'_>),
) {
    b.push_tag(&t).unwrap();
    draw(b);
    b.pop_tag().unwrap();
}

/// As [`tagged`], where the profile has the role; else the content alone.
fn tagged_if(
    on: bool,
    b: &mut SceneBuilder<'_>,
    role: &str,
    draw: impl FnOnce(&mut SceneBuilder<'_>),
) {
    if on {
        tagged(b, tag(role, ""), draw);
    } else {
        draw(b);
    }
}

pub const TAMIL: &str = "இந்த அறிக்கை கடந்த ஆண்டின் விற்பனையையும் செலவுகளையும் விளக்குகிறது. \
                     நன்றி, வணக்கம்; க்ஷேத்திரம் ஸ்ரீ கொள்கை.";

/// Two pages with everything the writer draws and tags; for PDF/A-1, without
/// transparency and the parts of tables PDF 1.4 does not have.
pub fn sample(set: impl FnOnce(&mut PdfWriter)) -> PdfWriter {
    report(set, true)
}

pub fn report(set: impl FnOnce(&mut PdfWriter), transparent: bool) -> PdfWriter {
    let mut w = writer(set);
    let mut pixels = vec![0u8; 4 * 4 * 4];
    for (i, p) in pixels.iter_mut().enumerate() {
        *p = if i % 4 == 3 && !transparent {
            255
        } else {
            (i * 4) as u8
        };
    }
    w.add_image(
        ImageRef(0),
        otf_pdf_write::pixels::Image::from_raw(
            otf_pdf_write::pixels::ImageDescriptor::new(
                4,
                4,
                otf_pdf_write::pixels::PixelFormat::Rgba8,
            )
            .unwrap(),
            pixels,
        )
        .unwrap(),
    )
    .unwrap();
    page(&mut w, |b| {
        fill(b, Rect::new(0.0, 0.0, 420.0, 12.0), 0x224488ff);
        tagged(b, tag("Sect", ""), |b| {
            tagged(b, tag("H1", ""), |b| {
                text(b, 20.0, 30.0, 25.0, "Annual report");
            });
            let tamil = ContentTag {
                lang: Some("ta"),
                ..tag("P", "summary")
            };
            tagged(b, tamil, |b| text(b, 11.0, 30.0, 60.0, TAMIL));
            tagged(b, tag("P", ""), |b| {
                text(b, 11.0, 30.0, 110.0, "Sales grew — வளர்ச்சி — again. See ");
                tagged(b, tag("Link", "site"), |b| {
                    text(b, 11.0, 30.0, 128.0, "the full figures");
                });
                // A translucent layer: its text is in a form.
                let alpha = if transparent { 0.6 } else { 1.0 };
                b.push_layer(Default::default(), alpha, Affine::IDENTITY, None)
                    .unwrap();
                text(b, 11.0, 30.0, 146.0, "Provisional. தற்காலிகம்.");
                b.pop_layer().unwrap();
                tagged(b, tag("Note", "n1"), |b| {
                    text(b, 8.0, 30.0, 164.0, "1. Before tax.");
                });
            });
            tagged(b, tag("H2", ""), |b| {
                text(b, 15.0, 30.0, 185.0, "Highlights")
            });
            tagged(b, tag("L", ""), |b| {
                for (i, item) in ["Two new shops", "புதிய கிளை"].iter().enumerate()
                {
                    let y = 210.0 + 18.0 * i as f64;
                    tagged(b, tag("LI", ""), |b| {
                        tagged(b, tag("Lbl", ""), |b| text(b, 11.0, 30.0, y, "•"));
                        tagged(b, tag("LBody", ""), |b| text(b, 11.0, 42.0, y, item));
                    });
                }
            });
            let chart = ContentTag {
                alt: Some("Bar chart: sales rose from 4 to 7 million"),
                ..tag("Figure", "chart")
            };
            tagged(b, chart, |b| {
                let stops = b
                    .intern_stops(&[
                        ColorStop::new(0.0, Color::from_rgba8_hex(0x3366ccff)),
                        ColorStop::new(
                            1.0,
                            Color::from_rgba8_hex(if transparent {
                                0x3366cc33
                            } else {
                                0x99ccffff
                            }),
                        ),
                    ])
                    .unwrap();
                if transparent {
                    let shadow = BoxShadow {
                        blur: 6.0,
                        ..BoxShadow::new(
                            Rect::new(30.0, 260.0, 130.0, 320.0),
                            RectRadii::new(4.0, 4.0, 4.0, 4.0),
                        )
                    };
                    b.box_shadow(
                        &shadow,
                        Affine::IDENTITY,
                        Color::from_srgb8(0, 0, 0, 80).into(),
                    )
                    .unwrap();
                }
                b.fill(
                    FillRule::NonZero,
                    Affine::IDENTITY,
                    &Paint::LinearGradient {
                        start: Point::new(30.0, 260.0),
                        end: Point::new(130.0, 320.0),
                        stops,
                        extend: Extend::Pad,
                    },
                    &path(Rect::new(30.0, 260.0, 130.0, 320.0)),
                )
                .unwrap();
                b.draw_image(
                    ImageRef(0),
                    Affine::translate(Vec2::new(150.0, 270.0)).then(Affine::IDENTITY),
                    Sampling::Nearest,
                    1.0,
                )
                .unwrap();
            });
            let formula = ContentTag {
                alt: Some("growth equals 7 over 4"),
                ..tag("Formula", "")
            };
            tagged(b, formula, |b| text(b, 11.0, 200.0, 280.0, "g = 7/4"));
        });
        tagged(b, tag("Artifact", ""), |b| text(b, 8.0, 200.0, 575.0, "1"));
    })
    .unwrap();
    page(&mut w, |b| {
        tagged(b, tag("P", "summary"), |b| {
            text(b, 11.0, 30.0, 25.0, "தொடர்ச்சி இங்கே.");
        });
        tagged(b, tag("Table", ""), |b| {
            fill(b, Rect::new(30.0, 60.0, 330.0, 61.0), 0x000000ff);
            tagged(b, tag("Caption", ""), |b| {
                text(b, 11.0, 30.0, 42.0, "Sales by year");
            });
            tagged_if(transparent, b, "THead", |b| {
                tagged(b, tag("TR", ""), |b| {
                    tagged(b, tag("TH", "year"), |b| text(b, 11.0, 30.0, 65.0, "ஆண்டு"));
                    tagged(b, tag("TH", "sales"), |b| {
                        text(b, 11.0, 130.0, 65.0, "Sales")
                    });
                });
            });
            tagged_if(transparent, b, "TBody", |b| {
                for (i, row) in [["2024", "4", "home"], ["2025", "7", "abroad"]]
                    .iter()
                    .enumerate()
                {
                    let y = 85.0 + 18.0 * i as f64;
                    tagged(b, tag("TR", ""), |b| {
                        let id = format!("y{i}");
                        tagged(b, tag("TH", &id), |b| text(b, 11.0, 30.0, y, row[0]));
                        tagged(b, tag("TD", ""), |b| text(b, 11.0, 130.0, y, row[1]));
                        tagged(b, tag("TD", ""), |b| text(b, 11.0, 230.0, y, row[2]));
                    });
                }
            });
        });
        tagged(b, tag("Artifact", ""), |b| text(b, 8.0, 200.0, 575.0, "௨"));
    })
    .unwrap();
    w.add_tagged_link(
        0,
        Rect::new(30.0, 128.0, 120.0, 143.0),
        Target::uri("https://example.com/figures"),
        "site",
    )
    .unwrap();
    w.set_tag_attributes("year", TagAttributes::new().scope(TableScope::Column));
    w.set_tag_attributes(
        "sales",
        TagAttributes::new().scope(TableScope::Column).col_span(2),
    );
    for id in ["y0", "y1"] {
        w.set_tag_attributes(id, TagAttributes::new().scope(TableScope::Row));
    }
    w
}

pub fn save(w: PdfWriter) -> Vec<u8> {
    let doc = w.finish().unwrap();
    let options = doc
        .pdfa()
        .map_or_else(SaveOptions::default, SaveOptions::for_pdfa);
    doc.save(&options).unwrap()
}

/// A page with what 2D-Engine 0.5 and 0.6 scenes add (D56, D57), tagged:
/// blend modes, groups, text modes and clips, patterns, soft masks and drop
/// shadows.
pub fn effects(set: impl FnOnce(&mut PdfWriter)) -> PdfWriter {
    let mut w = writer(set);
    page(&mut w, |b| {
        let area = |x: f64, y: f64| Rect::new(x, y, x + 60.0, y + 40.0);
        tagged(b, tag("H1", ""), |b| {
            let cast = DropShadow {
                offset: Vec2::new(1.0, 2.0),
                sigma: 1.5,
                ..DropShadow::new(Color::from_srgb8(0, 0, 0, 140))
            };
            b.push_layer_with_shadows(&LayerOptions::default(), &[cast], Affine::IDENTITY, None)
                .unwrap();
            text(b, 24.0, 30.0, 20.0, "Effects — விளைவுகள்");
            b.pop_layer().unwrap();
        });
        let figure = ContentTag {
            alt: Some("Swatches of every effect"),
            ..tag("Figure", "")
        };
        tagged(b, figure, |b| {
            fill(b, Rect::new(30.0, 70.0, 390.0, 100.0), 0xe0c040ff);
            for (i, blend) in BlendMode::ALL.into_iter().enumerate() {
                let options = LayerOptions {
                    blend,
                    isolated: i % 2 == 0,
                    knockout: i % 3 == 0,
                    ..LayerOptions::default()
                };
                let x = 30.0 + 22.0 * i as f64;
                b.push_layer_with(&options, Affine::IDENTITY, None).unwrap();
                fill(b, Rect::new(x, 80.0, x + 20.0, 120.0), 0x3070b0c0);
                b.pop_layer().unwrap();
            }
            for (i, kind) in [MaskKind::Alpha, MaskKind::Luminosity]
                .into_iter()
                .enumerate()
            {
                let at = area(30.0 + 80.0 * i as f64, 140.0);
                b.push_layer_with(&LayerOptions::default(), Affine::IDENTITY, None)
                    .unwrap();
                fill(b, at, 0x802040ff);
                b.push_mask(kind).unwrap();
                fill(b, at, 0xc0c0c080);
                b.pop_layer().unwrap();
                b.pop_layer().unwrap();
            }
            b.push_pattern(&Tiling::new(Rect::new(0.0, 0.0, 8.0, 8.0)))
                .unwrap();
            fill(b, Rect::new(0.0, 0.0, 4.0, 8.0), 0x206040ff);
            let pattern = b.pop_pattern().unwrap();
            let hatch = Paint::Pattern {
                pattern,
                transform: TransformRef::NONE,
                color: None,
            };
            b.fill(
                FillRule::NonZero,
                Affine::IDENTITY,
                &hatch,
                &path(area(190.0, 140.0)),
            )
            .unwrap();
        });
        tagged(b, tag("P", ""), |b| {
            for (i, mode) in TextRenderMode::ALL.into_iter().enumerate() {
                let y = 200.0 + 24.0 * i as f64;
                run(b, "வணக்கம்", 18.0, y, mode);
                if mode.clips() {
                    b.push_text_clip().unwrap();
                    fill(b, Rect::new(30.0, y - 6.0, 200.0, y), 0xc04020ff);
                    b.pop_layer().unwrap();
                }
            }
        });
    })
    .unwrap();
    w
}

/// One Tamil word as a run in `mode`, its baseline at `y`.
fn run(b: &mut SceneBuilder<'_>, text: &str, size: f32, y: f64, mode: TextRenderMode) {
    let font = &fonts()[1];
    let shapers = [Shaper::new(font, &Variations::new()).unwrap()];
    let laid = layout(&shapers, text, &LayoutOptions::new(size)).unwrap();
    let line = &laid.lines[0].runs[0];
    let y0 = line.glyphs[0].y;
    let glyphs: Vec<Glyph> = line
        .glyphs
        .iter()
        .map(|g| Glyph::new(g.id.0, g.x, g.y - y0))
        .collect();
    let clusters: Vec<u32> = line.glyphs.iter().map(|g| g.cluster).collect();
    let ink = Paint::hex(0x223344ff);
    let stroke = (StrokeStyle::new(0.5), Paint::hex(0xcc2200ff));
    let mut run = TextRun::new(FontRef(1), size, &ink, &glyphs);
    run.transform = Affine::translate(Vec2::new(30.0, y));
    run.mode = mode;
    run.stroke = mode.strokes().then_some((&stroke.0, &stroke.1));
    run.text = Some(SourceText::with_clusters(text, &clusters));
    b.draw_text_run(&run).unwrap();
}

pub fn open(bytes: &[u8]) -> Document {
    Document::open(bytes.to_vec(), OpenOptions::default()).unwrap()
}

/// Writes where `scripts/check-verapdf.sh` looks, for a veraPDF flavour.
pub fn write(flavour: &str, name: &str, bytes: &[u8]) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join("verapdf")
        .join(flavour);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(name);
    std::fs::write(&path, bytes).unwrap();
    path
}
