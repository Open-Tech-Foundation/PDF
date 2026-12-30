//! Build PDFs from scenes driven by arbitrary bytes: shapes, strokes with
//! dashes, gradients, tiling patterns, layers with clips, blend modes, groups,
//! soft masks and drop shadows, text in every render mode, tags (the structure tree), glyph runs
//! with source text, encoded images, links and page boxes, with extreme numbers mixed in. The
//! property is that nothing panics, and that any document `finish` returns
//! saves and reopens with every page it was given.
//!
//! An input reaches the target if its document is finished with a page.
#![no_main]

use libfuzzer_sys::fuzz_target;
use otf_pdf_doc::{Document, SaveOptions};
use otf_pdf_fuzz::record;
use otf_pdf_syntax::OpenOptions;
use otf_pdf_write::color::{BlendMode, BlendSpace, Color};
use otf_pdf_write::geom::{Affine, CornerRadii, Path, Point, Rect, Size, Vec2};
use otf_pdf_write::pixels::{Image, ImageDescriptor, PixelFormat};
use otf_pdf_write::scene::{
    BoxShadow, ColorStop, ContentTag, Dash, DropShadow, Extend, FillRule, FontIdentity, FontRef,
    Glyph, GlyphOptions, ImageRef, LayerOptions, MaskKind, Paint, PatternRef, Sampling, Scene,
    SceneBuilder, SceneUnit, SourceText, StrokeStyle, TextRenderMode, TextRun, Tiling,
};
use otf_pdf_write::{
    Annotation, AnnotationKind, Bookmark, Info, LAYER_ROLE, LabelStyle, Layer, NoteIcon, PageBoxes,
    PageLabels, PageLayout, PageMode, PdfA, PdfWriter, RenderingIntent, TableScope, TagAttributes,
    Target, UaProfile, ViewerPreferences,
};

/// Reads the input front to back; past its end, zeros.
struct Bytes<'a>(&'a [u8]);

impl Bytes<'_> {
    fn u8(&mut self) -> u8 {
        match self.0.split_first() {
            Some((b, rest)) => {
                self.0 = rest;
                *b
            }
            None => 0,
        }
    }
    fn u16(&mut self) -> u16 {
        u16::from_le_bytes([self.u8(), self.u8()])
    }
    /// Mostly ordinary values, sometimes the extremes a caller might pass.
    fn f64(&mut self) -> f64 {
        match self.u8() {
            0 => f64::NAN,
            1 => f64::INFINITY,
            2 => -1e300,
            3 => 1e-300,
            4 => f64::from_bits(u64::from(self.u16()) << 48),
            b => f64::from(self.u16()) / 64.0 - 128.0 + f64::from(b & 1),
        }
    }
    fn f32(&mut self) -> f32 {
        self.f64() as f32
    }
    fn take(&mut self, n: usize) -> &[u8] {
        let n = n.min(self.0.len());
        let (head, rest) = self.0.split_at(n);
        self.0 = rest;
        head
    }
    fn done(&self) -> bool {
        self.0.is_empty()
    }
}

fn path(b: &mut Bytes) -> Path {
    let mut p = Path::builder();
    if b.u8() % 2 == 0 {
        p.rect(Rect::new(b.f64(), b.f64(), b.f64(), b.f64()));
    } else {
        p.move_to(Point::new(b.f64(), b.f64()));
        for _ in 0..b.u8() % 6 {
            match b.u8() % 3 {
                0 => p.line_to(Point::new(b.f64(), b.f64())),
                1 => p.quad_to(Point::new(b.f64(), b.f64()), Point::new(b.f64(), b.f64())),
                _ => p.close(),
            };
        }
    }
    p.finish()
}

fn transform(b: &mut Bytes) -> Affine {
    match b.u8() % 4 {
        0 => Affine::IDENTITY,
        1 => Affine::translate(Vec2::new(b.f64(), b.f64())),
        2 => Affine::scale(b.f64()),
        _ => Affine::new([b.f64(), b.f64(), b.f64(), b.f64(), b.f64(), b.f64()]),
    }
}

fn paint(s: &mut SceneBuilder<'_>, b: &mut Bytes) -> Paint {
    let kind = b.u8() % 5;
    if kind == 4 {
        // One of the patterns made so far, or one that is not there, which
        // the builder refuses.
        let place = transform(b);
        let Ok(transform) = s.intern_transform(place) else {
            return Paint::hex(0x000000ff);
        };
        return Paint::Pattern {
            pattern: PatternRef(u32::from(b.u8() % 3)),
            transform,
            color: (b.u8() % 2 == 0).then(|| Color::from_srgb8(b.u8(), 9, 99, b.u8()).into()),
        };
    }
    if kind < 2 {
        return Paint::hex(u32::from(b.u16()) << 16 | u32::from(b.u16()));
    }
    let stops: Vec<ColorStop> = (0..b.u8() % 5)
        .map(|_| {
            ColorStop::new(
                b.f32(),
                Color::from_rgba8_hex(u32::from(b.u16()) << 16 | 0xff),
            )
        })
        .collect();
    let Ok(stops) = s.intern_stops(&stops) else {
        return Paint::hex(0x000000ff);
    };
    let extend = [Extend::Pad, Extend::Repeat, Extend::Reflect][usize::from(b.u8() % 3)];
    if kind == 2 {
        Paint::LinearGradient {
            start: Point::new(b.f64(), b.f64()),
            end: Point::new(b.f64(), b.f64()),
            stops,
            extend,
        }
    } else {
        Paint::RadialGradient {
            center: Point::new(b.f64(), b.f64()),
            radius: b.f64(),
            focal: (b.u8() % 2 == 0).then(|| Point::new(b.f64(), b.f64())),
            stops,
            extend,
        }
    }
}

/// One of a few names, so that some meet, or an arbitrary one.
fn name(b: &mut Bytes) -> String {
    match b.u8() % 4 {
        0 => "a".into(),
        1 => "b".into(),
        _ => String::from_utf8_lossy(b.take(6)).into_owned(),
    }
}

/// The catalog's entries (D51): destinations, labels, and how the document
/// opens. Missing pages and names are refused at the end.
fn catalog(w: &mut PdfWriter, b: &mut Bytes) {
    for _ in 0..b.u8() % 3 {
        let at = (b.u8() % 2 == 0).then(|| Point::new(b.f64(), b.f64()));
        let _ = w.add_named_destination(name(b), usize::from(b.u8() % 3), at);
    }
    let styles = [
        LabelStyle::Decimal,
        LabelStyle::UpperRoman,
        LabelStyle::LowerLetters,
    ];
    let labels = (0..b.u8() % 3)
        .map(|_| {
            PageLabels::new(usize::from(b.u8() % 3), styles[usize::from(b.u8() % 3)])
                .with_prefix(name(b))
                .starting_at(u32::from(b.u16()) << (b.u8() % 17))
        })
        .collect();
    let _ = w.set_page_labels(labels);
    match b.u8() % 4 {
        0 => w.set_page_mode(PageMode::FullScreen),
        1 => w.set_page_layout(PageLayout::OneColumn),
        2 => {
            let _ = w.set_open_action(Target::named(name(b)));
        }
        _ => w.set_bookmarks(vec![Bookmark::new(name(b), Target::named(name(b)))]),
    }
}

/// Draws one page's worth of operations into `s`.
fn draw(s: &mut SceneBuilder<'_>, b: &mut Bytes) {
    for _ in 0..b.u8() % 24 {
        let _ = match b.u8() % 16 {
            0 | 1 => {
                let rule = if b.u8() % 2 == 0 {
                    FillRule::NonZero
                } else {
                    FillRule::EvenOdd
                };
                let (t, p) = (transform(b), paint(s, b));
                s.fill(rule, t, &p, &path(b))
            }
            2 => {
                let mut style = StrokeStyle::new(b.f32());
                if b.u8() % 2 == 0 {
                    let pattern: Vec<f32> = (0..b.u8() % 4).map(|_| b.f32()).collect();
                    style.dash = Some(Dash::new(&pattern, b.f32()));
                }
                let (t, p) = (transform(b), paint(s, b));
                s.stroke(&style, t, &p, &path(b))
            }
            3 => {
                let clip = (b.u8() % 2 == 0).then(|| path(b));
                s.push_layer(Default::default(), b.f32(), transform(b), clip.as_ref())
            }
            4 => s.pop_layer(),
            5 => {
                let len = usize::from(b.u8() % 12);
                let text: String = String::from_utf8_lossy(b.take(len)).into();
                let glyphs: Vec<Glyph> = (0..b.u8() % 8)
                    .map(|_| Glyph {
                        id: u32::from(b.u16() % 300),
                        x: b.f32(),
                        y: b.f32(),
                    })
                    .collect();
                let clusters: Vec<u32> = glyphs.iter().map(|_| u32::from(b.u8() % 14)).collect();
                let source = match b.u8() % 3 {
                    0 => None,
                    1 => Some(SourceText::whole(&text)),
                    _ => Some(SourceText::with_clusters(&text, &clusters)),
                };
                let (t, p) = (transform(b), paint(s, b));
                // FontRef(1) is recorded but never given to the writer: a
                // missing font must be refused.
                let font = FontRef(u32::from(b.u8() % 16 == 1));
                s.draw_glyphs(
                    font,
                    b.f32(),
                    t,
                    &p,
                    &glyphs,
                    GlyphOptions::default(),
                    source,
                )
            }
            6 => {
                let sampling = if b.u8() % 2 == 0 {
                    Sampling::Nearest
                } else {
                    Sampling::Bilinear
                };
                s.draw_image(
                    ImageRef(u32::from(b.u8() % 16 == 1)),
                    transform(b),
                    sampling,
                    b.f32(),
                )
            }
            8 => {
                // Any box, radii, offset, blur and spread, inset or not;
                // invalid values are refused by the builder.
                let shadow = BoxShadow {
                    offset: Vec2::new(b.f64(), b.f64()),
                    blur: b.f64(),
                    spread: b.f64(),
                    inset: b.u8() % 2 == 0,
                    ..BoxShadow::new(
                        Rect::new(b.f64(), b.f64(), b.f64(), b.f64()),
                        CornerRadii::from_array(std::array::from_fn(|_| b.f64())),
                    )
                };
                let color = Color::from_srgb8(b.u8(), b.u8(), b.u8(), b.u8());
                s.box_shadow(&shadow, transform(b), color.into())
            }
            7 => {
                // Mostly roles that exist, IDs that meet across pages.
                let roles = [
                    "P", "Document", "Artifact", "Link", "Table", "TR", "TH", "Figure", "H1", "H3",
                    "Sect", "Span",
                ];
                let role = match usize::from(b.u8()) {
                    1 => "Nonsense",
                    n => roles[n % roles.len()],
                };
                let layer = b.u8() % 6 == 1;
                let role = if layer { LAYER_ROLE } else { role };
                let id = name(b);
                s.push_tag(&ContentTag {
                    role: (layer || b.u8() % 8 != 0).then_some(role),
                    id: (layer || b.u8() % 2 == 0).then_some(id.as_str()),
                    alt: (b.u8() % 4 == 0).then_some("x"),
                    lang: (b.u8() % 4 == 0).then_some("ta"),
                })
            }
            9 | 10 => {
                let options = LayerOptions {
                    blend: BlendMode::ALL[usize::from(b.u8() % 16)],
                    alpha: b.f32(),
                    isolated: b.u8() % 2 == 0,
                    knockout: b.u8() % 2 == 0,
                };
                let shadows: Vec<DropShadow> = (0..b.u8() % 3)
                    .map(|_| DropShadow {
                        offset: Vec2::new(b.f64(), b.f64()),
                        sigma: b.f64(),
                        ..DropShadow::new(Color::from_srgb8(b.u8(), 0, 0, b.u8()))
                    })
                    .collect();
                let clip = (b.u8() % 2 == 0).then(|| path(b));
                s.push_layer_with_shadows(&options, &shadows, transform(b), clip.as_ref())
            }
            11 => s.push_mask(if b.u8() % 2 == 0 {
                MaskKind::Alpha
            } else {
                MaskKind::Luminosity
            }),
            12 | 13 => {
                // A run in any mode, and mostly the clip it asks for.
                let mode = TextRenderMode::ALL[usize::from(b.u8() % 8)];
                let (fill, ink) = (paint(s, b), paint(s, b));
                let style = StrokeStyle::new(b.f32());
                let glyphs: Vec<Glyph> = (0..b.u8() % 5)
                    .map(|_| Glyph::new(u32::from(b.u16() % 300), b.f32(), b.f32()))
                    .collect();
                let mut run = TextRun::new(FontRef(0), b.f32(), &fill, &glyphs);
                run.letter_spacing = [None, None, Some(0.0), Some(1.0)][usize::from(b.u8() % 4)];
                run.transform = transform(b);
                run.mode = mode;
                run.stroke = mode.strokes().then_some((&style, &ink));
                run.options.synthetic_bold = if b.u8() % 4 == 0 { 0.05 } else { 0.0 };
                run.text = Some(SourceText::whole("run"));
                s.draw_text_run(&run).and_then(|_| {
                    if mode.clips() && b.u8() % 8 != 0 {
                        s.push_text_clip()
                    } else {
                        Ok(())
                    }
                })
            }
            14 => {
                let uncolored = b.u8() % 2 == 0;
                let tiling = if b.u8() % 4 == 1 {
                    Tiling {
                        x_step: b.f64(),
                        y_step: b.f64(),
                        uncolored,
                        ..Tiling::new(Rect::new(b.f64(), b.f64(), b.f64(), b.f64()))
                    }
                } else {
                    let side = f64::from(b.u8() % 32) + 1.0;
                    Tiling {
                        uncolored,
                        ..Tiling::new(Rect::new(0.0, 0.0, side, side))
                    }
                };
                s.push_pattern(&tiling).and_then(|_| {
                    let (t, p, area) = (transform(b), paint(s, b), path(b));
                    let _ = s.fill(FillRule::NonZero, t, &p, &area);
                    s.pop_pattern().map(|_| ())
                })
            }
            _ => s.pop_tag(),
        };
    }
}

/// Annotations of every kind on page `page`, drawn by `scene` where they take
/// one.
fn annotate(w: &mut PdfWriter, b: &mut Bytes<'_>, page: usize, scene: &Scene) {
    for _ in 0..1 + b.u8() % 3 {
        let area = Rect::new(b.f64(), b.f64(), b.f64(), b.f64());
        let kind = match b.u8() % 7 {
            0 => AnnotationKind::Text {
                at: area.origin(),
                icon: NoteIcon::Comment,
                open: true,
            },
            1 => AnnotationKind::Highlight(vec![area]),
            2 => AnnotationKind::Underline(vec![area, Rect::new(0.0, 0.0, b.f64(), 9.0)]),
            3 => AnnotationKind::StrikeOut(vec![area]),
            4 => AnnotationKind::FreeText {
                area,
                scene,
                font_size: b.f64(),
            },
            5 => AnnotationKind::Stamp { area, scene },
            _ => AnnotationKind::Ink {
                strokes: vec![vec![area.origin(), Point::new(area.x1, area.y1)]],
                width: b.f64(),
            },
        };
        let color = Color::from_srgb8(b.u8(), b.u8(), b.u8(), b.u8());
        let _ = w.add_annotation(page, &Annotation::new(kind, name(b)).with_color(color));
    }
}

fuzz_target!(|data: &[u8]| {
    let mut b = Bytes(data);
    let mut w = PdfWriter::new();
    // Shadow masks: a small limit, so masks stay cheap and the limit is
    // reached, at any resolution, an invalid one refused.
    w.set_max_mask_pixels(u64::from(b.u16()) * 4);
    let _ = w.set_shadow_resolution(b.f64());
    // Sometimes to PDF/UA-1, with what it wants of the document, so that
    // what is left to refuse is the tags' and the text's.
    let ua = b.u8() % 4 == 0;
    if ua {
        w.set_ua_profile(UaProfile::Ua1).expect("no page yet");
        w.set_info(Info {
            title: Some("t".into()),
            ..Info::default()
        });
        w.set_lang("ta").expect("a language");
        let mut prefs = ViewerPreferences::default();
        prefs.display_doc_title = true;
        w.set_viewer_preferences(prefs).expect("preferences");
    }
    // And to PDF/A, whose claim holds the document when it is saved.
    let pdfa = PdfA::ALL.get(usize::from(b.u8() % 24)).copied();
    if let Some(profile) = pdfa {
        w.set_pdfa_profile(profile).expect("no page yet");
    }
    let font = otf_fonts_core::Font::from_bytes(otf_fonts_bundled::FONTS[0].data.into(), 0).ok();
    let given = font
        .as_ref()
        .map(|f| FontIdentity::new(f.fingerprint(), f.index()));
    if let Some(font) = font {
        w.add_font(FontRef(0), font);
    }
    // The IDs `name` gives most; another is refused.
    if b.u8() % 4 != 0 {
        w.add_layer("a", Layer::new("A")).expect("the first");
        let _ = w.add_layer(name(&mut b), Layer::new("B").hidden().locked());
    }
    // ImageRef(0) is a small image with alpha, or sometimes arbitrary encoded
    // bytes (JPEG passthrough or decode); ImageRef(1) is never added.
    // Or one of few colours, or one colour with holes: a palette, a stencil.
    let pixels: Vec<u8> = match b.u8() % 4 {
        kind @ 0..2 => {
            let dark = [b.u8(), 0, 0, 255];
            let light = [9, 9, 9, if kind == 0 { 0 } else { 255 }];
            let of = b.u8() % 7 + 2;
            (0..=255u8)
                .flat_map(|i| if i % of == 0 { dark } else { light })
                .collect()
        }
        _ => (0..1024u32).map(|i| (i * 17 % 256) as u8).collect(),
    };
    let small =
        ImageDescriptor::new(16, 16, PixelFormat::Rgba8).and_then(|d| Image::from_raw(d, pixels));
    if let Ok(small) = small {
        // Sometimes in a profile that is no more than a header, or less.
        let small = if b.u8() % 4 == 1 {
            let mut profile = vec![0; 132];
            profile[3] = 132;
            profile[8] = b.u8() % 6;
            profile[12..20].copy_from_slice(b"mntrRGB ");
            profile[36..40].copy_from_slice(b"acsp");
            profile.truncate(usize::from(b.u8()).max(100));
            small.with_icc_profile(Some(profile))
        } else {
            small
        };
        let _ = w.add_image(ImageRef(0), small);
        let intent = [
            RenderingIntent::Perceptual,
            RenderingIntent::Saturation,
            RenderingIntent::AbsoluteColorimetric,
        ]
        .get(usize::from(b.u8() % 6));
        w.set_image_intent(ImageRef(0), intent.copied())
            .expect("an image was added");
    }
    if b.u8() % 8 == 1 {
        let len = usize::from(b.u16() % 2048);
        let image = b.take(len).to_vec();
        let _ = w.add_encoded_image(ImageRef(0), image);
    }

    let mut pages = 0;
    for _ in 0..1 + b.u8() % 3 {
        let unit = if b.u8() % 2 == 0 {
            SceneUnit::Point
        } else {
            SceneUnit::Millimeter
        };
        // Read before the scene, which may use the input up: a page of no
        // size is refused, with everything on it.
        let size = match b.u8() % 16 {
            1 => Size::new(b.f64(), b.f64()),
            _ => Size::new(120.0, 90.0),
        };
        let mut scene = Scene::with_unit(unit);
        let mut s = SceneBuilder::new(&mut scene);
        // Either blend space: an sRGB page with transparency is a group.
        if b.u8() % 2 == 0 {
            let _ = s.set_blend_space(BlendSpace::Srgb);
        }
        // Handle 0 is mostly recorded as the face the writer was given, and
        // sometimes as another, which the writer must refuse as a mismatch
        // (2D-Engine D-97).
        let zero = match (given, b.u8() % 16) {
            (Some(id), 0..=14) => id,
            _ => FontIdentity::new(u64::from(b.u16()), u32::from(b.u8() % 2)),
        };
        let _ = s.add_font(FontRef(0), zero);
        let _ = s.add_font(FontRef(1), FontIdentity::new(1, 0));
        draw(&mut s, &mut b);
        // Mostly what is left open is closed, or the scene is refused.
        if b.u8() % 16 != 1 {
            while s.pop_tag().is_ok() || s.pop_layer().is_ok() {}
        }
        if s.finish().is_err() {
            continue;
        }
        if w.add_scene(&scene, size).is_ok() {
            pages += 1;
            if b.u8() % 4 == 1 {
                annotate(&mut w, &mut b, pages - 1, &scene);
            }
        }
        if b.done() {
            break;
        }
    }
    for _ in 0..(b.u8() % 12).saturating_sub(9) {
        let area = Rect::new(b.f64(), b.f64(), b.f64(), b.f64());
        let target = match b.u8() % 4 {
            3 => Target::named(name(&mut b)),
            0 => Target::uri(String::from_utf8_lossy(b.take(16)).into_owned()),
            1 => Target::page(usize::from(b.u8() % 4)),
            _ => Target::page_at(usize::from(b.u8() % 4), Point::new(b.f64(), b.f64())),
        };
        let page = usize::from(b.u8() % 4);
        let _ = if b.u8() % 2 == 0 {
            w.add_link(page, area, target)
        } else {
            w.add_tagged_link(page, area, target, name(&mut b))
        };
    }
    if b.u8() % 2 == 0 {
        let boxes = PageBoxes::for_print(Rect::new(b.f64(), b.f64(), b.f64(), b.f64()), b.f64())
            .art(Rect::new(b.f64(), b.f64(), b.f64(), b.f64()));
        let _ = w.set_page_boxes(usize::from(b.u8() % 4), boxes);
    }

    if b.u8() % 8 == 1 {
        catalog(&mut w, &mut b);
    }

    if b.u8() % 16 == 1 {
        let scopes = [TableScope::Row, TableScope::Column, TableScope::Both];
        let mut attributes = TagAttributes::new().actual_text(name(&mut b));
        if b.u8() % 2 == 0 {
            attributes = attributes
                .scope(scopes[usize::from(b.u8() % 3)])
                .col_span(u32::from(b.u8()));
        }
        w.set_tag_attributes(name(&mut b), attributes);
    }

    let finished = w.finish();
    record(finished.is_ok() && pages > 0);
    if let Ok(doc) = finished {
        let saved = doc
            .save(&pdfa.map_or_else(SaveOptions::default, SaveOptions::for_pdfa))
            .expect("a finished document saves");
        let reopened = Document::open(saved, OpenOptions::default()).expect("and reopens");
        assert_eq!(reopened.pages().expect("with its pages").len(), pages);
        assert_eq!(
            reopened.page_label_texts().expect("and labels").len(),
            pages
        );
        reopened.named_destinations().expect("and destinations");
        assert_eq!(reopened.pdfua_part(), ua.then_some(1));
        assert_eq!(reopened.pdfa(), pdfa);
        // A tagged document is one tree, and writing it back changes nothing.
        let tree = reopened.structure().expect("and structure");
        assert_eq!(reopened.is_tagged(), tree.len() == 1);
        let mut again = reopened;
        if !tree.is_empty() {
            again.set_structure(&tree).expect("which writes back");
            assert_eq!(again.structure().expect("and reads again"), tree);
        }
    }
});
