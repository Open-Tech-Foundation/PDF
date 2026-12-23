//! What 2D-Engine 0.5 and 0.6 scenes can say beyond fills (DECISIONS.md D56,
//! D57): blend modes, isolated and knockout groups, text render modes,
//! tiling patterns, soft masks and drop shadows. Each is read back from the
//! file, and rendered by other readers and compared with 2D-Engine's CPU
//! render of the same scene.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

use std::process::Command;

use otf_2d_engine_cpu::{CpuRenderer, ImageView, PixelFormat, Pixmap, RenderParams};
use otf_fonts::{Font, LayoutOptions, Shaper, Variations, layout};
use otf_pdf_doc::{Document, SaveOptions};
use otf_pdf_syntax::{Dict, Object, OpenOptions};
use otf_pdf_text::TextExtractor;
use otf_pdf_write::color::{BlendMode, BlendSpace, Color};
use otf_pdf_write::geom::{Affine, Path, Point, Rect, Size, Vec2};
use otf_pdf_write::scene::{
    ColorStop, DropShadow, Extend, FillRule, FontIdentity, FontRef, Glyph, ImageRef, LayerOptions,
    MaskKind, Paint, Sampling, Scene, SceneBuilder, SceneUnit, SourceText, StrokeStyle,
    TextRenderMode, TextRun, Tiling, TransformRef,
};
use otf_pdf_write::{Error, PdfWriter};
use otf_pixels::{EncodeOptions, Format, Image, ImageDescriptor};

const SIZE: (u32, u32) = (240, 200);

fn font() -> Font {
    Font::from_bytes(otf_fonts_bundled::FONTS[0].data.into(), 0).unwrap()
}

/// An 8 × 8 image, opaque left to transparent right, premultiplied.
fn premultiplied() -> Vec<u8> {
    (0..64u32)
        .flat_map(|i| {
            let a = 255 - (i % 8) * 36;
            [200 * a / 255, 60 * a / 255, 30 * a / 255, a].map(|v| v as u8)
        })
        .collect()
}

fn straight() -> Vec<u8> {
    (0..64u32)
        .flat_map(|i| [200, 60, 30, (255 - (i % 8) * 36) as u8])
        .collect()
}

/// A scene in CSS pixels, in sRGB, on an opaque white page.
fn scene(build: impl FnOnce(&mut SceneBuilder<'_>)) -> Scene {
    let mut scene = Scene::with_unit(SceneUnit::Pixel);
    let mut b = SceneBuilder::new(&mut scene);
    b.set_blend_space(BlendSpace::Srgb).unwrap();
    let f = font();
    b.add_font(FontRef(0), FontIdentity::new(f.fingerprint(), f.index()))
        .unwrap();
    let (w, h) = (f64::from(SIZE.0), f64::from(SIZE.1));
    fill(&mut b, 0xffffffff, Rect::new(0.0, 0.0, w, h));
    build(&mut b);
    b.finish().unwrap();
    scene
}

fn path(r: Rect) -> Path {
    let mut p = Path::builder();
    p.rect(r);
    p.finish()
}

fn circle(x: f64, y: f64, r: f64) -> Path {
    let mut p = Path::builder();
    p.circle(Point::new(x, y), r);
    p.finish()
}

fn paint(b: &mut SceneBuilder<'_>, paint: &Paint, path: &Path) {
    b.fill(FillRule::NonZero, Affine::IDENTITY, paint, path)
        .unwrap();
}

fn fill(b: &mut SceneBuilder<'_>, color: u32, r: Rect) {
    paint(b, &Paint::hex(color), &path(r));
}

fn layer(
    b: &mut SceneBuilder<'_>,
    options: LayerOptions,
    draw: impl FnOnce(&mut SceneBuilder<'_>),
) {
    b.push_layer_with(&options, Affine::IDENTITY, None).unwrap();
    draw(b);
    b.pop_layer().unwrap();
}

fn masked(
    b: &mut SceneBuilder<'_>,
    kind: MaskKind,
    draw: impl FnOnce(&mut SceneBuilder<'_>),
    mask: impl FnOnce(&mut SceneBuilder<'_>),
) {
    layer(b, LayerOptions::default(), |b| {
        draw(b);
        b.push_mask(kind).unwrap();
        mask(b);
        b.pop_layer().unwrap();
    });
}

/// One line of text, its baseline at `y`.
struct Line<'a> {
    text: &'a str,
    at: (f64, f64),
    size: f32,
    mode: TextRenderMode,
    fill: Paint,
    stroke: Option<(StrokeStyle, Paint)>,
    bold: f32,
}

impl<'a> Line<'a> {
    fn new(text: &'a str, x: f64, y: f64, size: f32) -> Self {
        Line {
            text,
            at: (x, y),
            size,
            mode: TextRenderMode::Fill,
            fill: Paint::hex(0x223344ff),
            stroke: None,
            bold: 0.0,
        }
    }

    fn mode(mut self, mode: TextRenderMode) -> Self {
        self.mode = mode;
        if mode.strokes() {
            self.stroke = Some((StrokeStyle::new(1.0), Paint::hex(0xcc2200ff)));
        }
        self
    }

    fn draw(&self, b: &mut SceneBuilder<'_>) {
        let f = font();
        let shapers = [Shaper::new(&f, &Variations::new()).unwrap()];
        let laid = layout(&shapers, self.text, &LayoutOptions::new(self.size)).unwrap();
        let run = &laid.lines[0].runs[0];
        let y0 = run.glyphs[0].y;
        let glyphs: Vec<Glyph> = run
            .glyphs
            .iter()
            .map(|g| Glyph::new(g.id.0, g.x, g.y - y0))
            .collect();
        let clusters: Vec<u32> = run.glyphs.iter().map(|g| g.cluster).collect();
        let mut text = TextRun::new(FontRef(0), self.size, &self.fill, &glyphs);
        text.transform = Affine::translate(Vec2::new(self.at.0, self.at.1));
        text.mode = self.mode;
        text.stroke = self.stroke.as_ref().map(|(s, p)| (s, p));
        text.options.synthetic_bold = self.bold;
        text.text = Some(SourceText::with_clusters(self.text, &clusters));
        b.draw_text_run(&text).unwrap();
    }
}

// ------------------------------------------------------------ the scenes

/// All sixteen modes over a gradient of backdrops, as whole layers.
fn blends() -> Scene {
    scene(|b| {
        for (i, blend) in BlendMode::ALL.into_iter().enumerate() {
            let (x, y) = ((i % 4) as f64 * 60.0, (i / 4) as f64 * 50.0);
            for (j, color) in [0x204080ff, 0xe0b020ff, 0x60c090ff, 0xf0f0f0ff]
                .into_iter()
                .enumerate()
            {
                let x = x + 4.0 + j as f64 * 13.0;
                fill(b, color, Rect::new(x, y + 4.0, x + 13.0, y + 46.0));
            }
            let options = LayerOptions {
                blend,
                alpha: if i % 2 == 0 { 1.0 } else { 0.7 },
                ..LayerOptions::default()
            };
            layer(b, options, |b| {
                fill(
                    b,
                    0xd05030ff,
                    Rect::new(x + 2.0, y + 8.0, x + 58.0, y + 24.0),
                );
                fill(
                    b,
                    0x3090c0c0,
                    Rect::new(x + 2.0, y + 28.0, x + 58.0, y + 42.0),
                );
            });
        }
    })
}

/// The four kinds of group, with a blend and overlapping translucency in.
fn groups(kinds: &[(bool, bool)]) -> Scene {
    scene(|b| {
        for (i, (isolated, knockout)) in kinds.iter().copied().enumerate() {
            let (x, y) = ((i % 2) as f64 * 120.0, (i / 2) as f64 * 100.0);
            fill(
                b,
                0xe0c040ff,
                Rect::new(x + 10.0, y + 10.0, x + 110.0, y + 50.0),
            );
            let options = LayerOptions {
                isolated,
                knockout,
                ..LayerOptions::default()
            };
            layer(b, options, |b| {
                fill(
                    b,
                    0x3060c080,
                    Rect::new(x + 20.0, y + 20.0, x + 70.0, y + 80.0),
                );
                let multiply = LayerOptions {
                    blend: BlendMode::Multiply,
                    ..LayerOptions::default()
                };
                layer(b, multiply, |b| {
                    fill(
                        b,
                        0xc05080ff,
                        Rect::new(x + 50.0, y + 30.0, x + 100.0, y + 70.0),
                    );
                });
            });
        }
    })
}

/// Tr 0 to 7, those that clip each with stripes behind the text.
fn text_modes() -> Scene {
    scene(|b| {
        for (i, mode) in TextRenderMode::ALL.into_iter().enumerate() {
            let (x, y) = ((i / 4) as f64 * 120.0 + 6.0, (i % 4) as f64 * 48.0 + 40.0);
            Line::new("Text", x, y, 44.0).mode(mode).draw(b);
            if mode.clips() {
                b.push_text_clip().unwrap();
                for n in 0..6 {
                    let y = y - 34.0 + f64::from(n) * 8.0;
                    fill(b, 0x20a060ff, Rect::new(x, y, x + 110.0, y + 4.0));
                }
                b.pop_layer().unwrap();
            }
        }
    })
}

/// Clips PDF's modes cannot give as the text is drawn: two runs at once, an
/// emboldened run, a translucent one, and a fade.
fn text_clips() -> Scene {
    scene(|b| {
        let stripes = |b: &mut SceneBuilder<'_>, y: f64| {
            for n in 0..6 {
                let y = y - 34.0 + f64::from(n) * 8.0;
                fill(b, 0x8020c0ff, Rect::new(0.0, y, 240.0, y + 5.0));
            }
        };
        Line::new("Two", 6.0, 40.0, 44.0)
            .mode(TextRenderMode::Clip)
            .draw(b);
        Line::new("runs", 100.0, 40.0, 44.0)
            .mode(TextRenderMode::FillClip)
            .draw(b);
        b.push_text_clip().unwrap();
        stripes(b, 40.0);
        b.pop_layer().unwrap();

        let mut bold = Line::new("Bold", 6.0, 90.0, 44.0).mode(TextRenderMode::Clip);
        bold.bold = 0.04;
        bold.draw(b);
        b.push_text_clip().unwrap();
        stripes(b, 90.0);
        b.pop_layer().unwrap();

        let mut faint = Line::new("Faint", 6.0, 140.0, 44.0).mode(TextRenderMode::FillStroke);
        faint.stroke = Some((StrokeStyle::new(4.0), Paint::hex(0xcc220080)));
        faint.draw(b);
    })
}

fn stripe_tile(b: &mut SceneBuilder<'_>, uncolored: bool) -> otf_pdf_write::scene::PatternRef {
    b.push_pattern(&Tiling {
        uncolored,
        ..Tiling::new(Rect::new(0.0, 0.0, 12.0, 12.0))
    })
    .unwrap();
    fill(b, 0xe06020ff, Rect::new(0.0, 0.0, 6.0, 6.0));
    fill(b, 0x2060e0ff, Rect::new(6.0, 6.0, 12.0, 12.0));
    b.pop_pattern().unwrap()
}

/// Coloured, uncoloured, moved, with gaps, on a stroke and on text, and a
/// pattern in a pattern.
fn patterns() -> Scene {
    scene(|b| {
        let pattern = |pattern, transform, color| Paint::Pattern {
            pattern,
            transform,
            color,
        };
        let tile = stripe_tile(b, false);
        let plain = pattern(tile, TransformRef::NONE, None);
        paint(b, &plain, &path(Rect::new(12.0, 12.0, 72.0, 72.0)));
        let moved = b
            .intern_transform(Affine::new([1.0, 0.0, 0.0, 1.0, 5.0, 3.0]))
            .unwrap();
        paint(
            b,
            &pattern(tile, moved, None),
            &path(Rect::new(84.0, 12.0, 144.0, 72.0)),
        );
        let stencil = stripe_tile(b, true);
        let color = Some(Color::from_srgb8(20, 120, 60, 160).into());
        paint(
            b,
            &pattern(stencil, TransformRef::NONE, color),
            &path(Rect::new(156.0, 12.0, 228.0, 72.0)),
        );
        b.push_pattern(&Tiling {
            x_step: 20.0,
            y_step: 16.0,
            ..Tiling::new(Rect::new(0.0, 0.0, 12.0, 12.0))
        })
        .unwrap();
        paint(b, &plain, &path(Rect::new(2.0, 2.0, 12.0, 12.0)));
        let nested = b.pop_pattern().unwrap();
        paint(
            b,
            &pattern(nested, TransformRef::NONE, None),
            &path(Rect::new(20.0, 80.0, 100.0, 128.0)),
        );
        b.stroke(
            &StrokeStyle::new(24.0),
            Affine::IDENTITY,
            &plain,
            &path(Rect::new(132.0, 96.0, 216.0, 132.0)),
        )
        .unwrap();
        let mut text = Line::new("Hatch", 12.0, 188.0, 50.0);
        text.fill = plain;
        text.draw(b);
    })
}

fn fade(b: &mut SceneBuilder<'_>, from: u32, to: u32, x0: f64, x1: f64) -> Paint {
    let stops = b
        .intern_stops(&[
            ColorStop::new(0.0, Color::from_rgba8_hex(from)),
            ColorStop::new(1.0, Color::from_rgba8_hex(to)),
        ])
        .unwrap();
    Paint::LinearGradient {
        start: Point::new(x0, 0.0),
        end: Point::new(x1, 0.0),
        stops,
        extend: Extend::Pad,
    }
}

/// Alpha and luminosity masks: a fade of each, colours whose luminance PDF
/// weighs differently, text as a mask, and a mask in a mask.
fn masks() -> Scene {
    scene(|b| {
        let blue = |b: &mut SceneBuilder<'_>| fill(b, 0x1040c0ff, Rect::new(8.0, 8.0, 112.0, 60.0));
        masked(b, MaskKind::Alpha, blue, |b| {
            let p = fade(b, 0x000000ff, 0x00000000, 8.0, 112.0);
            paint(b, &p, &path(Rect::new(8.0, 14.0, 112.0, 54.0)));
        });
        let green = |b: &mut SceneBuilder<'_>| {
            fill(b, 0x107030ff, Rect::new(128.0, 8.0, 232.0, 60.0));
        };
        masked(b, MaskKind::Luminosity, green, |b| {
            let p = fade(b, 0xffffffff, 0x000000ff, 128.0, 232.0);
            paint(b, &p, &path(Rect::new(120.0, 14.0, 240.0, 54.0)));
        });
        let dark =
            |b: &mut SceneBuilder<'_>| fill(b, 0x202020ff, Rect::new(8.0, 70.0, 112.0, 122.0));
        masked(b, MaskKind::Luminosity, dark, |b| {
            for (i, c) in [0xff0000ff, 0x00ff00ff, 0x0000ffff, 0xffff0080]
                .into_iter()
                .enumerate()
            {
                let x = 8.0 + i as f64 * 26.0;
                fill(b, c, Rect::new(x, 76.0, x + 26.0, 116.0));
            }
        });
        let red =
            |b: &mut SceneBuilder<'_>| fill(b, 0xc02020ff, Rect::new(120.0, 70.0, 240.0, 122.0));
        masked(b, MaskKind::Alpha, red, |b| {
            Line::new("Mask", 124.0, 112.0, 44.0).draw(b);
        });
        let grey =
            |b: &mut SceneBuilder<'_>| fill(b, 0x404040ff, Rect::new(8.0, 132.0, 232.0, 192.0));
        masked(b, MaskKind::Alpha, grey, |b| {
            masked(
                b,
                MaskKind::Luminosity,
                |b| fill(b, 0x000000ff, Rect::new(16.0, 138.0, 224.0, 186.0)),
                |b| {
                    paint(b, &Paint::hex(0xffffffff), &circle(80.0, 162.0, 22.0));
                    paint(b, &Paint::hex(0x808080ff), &circle(150.0, 162.0, 22.0));
                },
            );
        });
    })
}

fn shadow(x: f64, y: f64, sigma: f64, color: u32) -> DropShadow {
    DropShadow {
        offset: Vec2::new(x, y),
        sigma,
        ..DropShadow::new(Color::from_rgba8_hex(color))
    }
}

fn casting(
    b: &mut SceneBuilder<'_>,
    options: LayerOptions,
    shadows: &[DropShadow],
    draw: impl FnOnce(&mut SceneBuilder<'_>),
) {
    b.push_layer_with_shadows(&options, shadows, Affine::IDENTITY, None)
        .unwrap();
    draw(b);
    b.pop_layer().unwrap();
}

/// Shapes, text (two shadows), an image with alpha, a masked and faded
/// group, and a chain of two.
fn drop_shadows() -> Scene {
    scene(|b| {
        let plain = LayerOptions::default();
        casting(b, plain, &[shadow(4.0, 5.0, 3.0, 0x000000a0)], |b| {
            paint(b, &Paint::hex(0x3366ccff), &circle(40.0, 40.0, 24.0));
        });
        let two = [
            shadow(2.0, 3.0, 1.5, 0x000000c0),
            shadow(0.0, 0.0, 6.0, 0xff8800ff),
        ];
        casting(b, plain, &two, |b| {
            Line::new("Glow", 92.0, 56.0, 50.0).draw(b);
        });
        casting(b, plain, &[shadow(5.0, 5.0, 2.0, 0x203060ff)], |b| {
            let place = Affine::new([6.0, 0.0, 0.0, 6.0, 16.0, 84.0]);
            b.draw_image(ImageRef(0), place, Sampling::Nearest, 1.0)
                .unwrap();
        });
        let faded = LayerOptions {
            alpha: 0.6,
            ..plain
        };
        casting(b, faded, &[shadow(6.0, 6.0, 3.0, 0x000000ff)], |b| {
            fill(b, 0x208040ff, Rect::new(92.0, 84.0, 152.0, 132.0));
            b.push_mask(MaskKind::Alpha).unwrap();
            paint(b, &Paint::hex(0x000000ff), &circle(122.0, 108.0, 22.0));
            b.pop_layer().unwrap();
        });
        casting(b, plain, &[shadow(18.0, 0.0, 2.0, 0x00800080)], |b| {
            casting(b, plain, &[shadow(0.0, 14.0, 2.0, 0x800000c0)], |b| {
                fill(b, 0x606060ff, Rect::new(176.0, 90.0, 200.0, 114.0));
            });
        });
        // Not blurred at all, and past the page's edge.
        casting(b, plain, &[shadow(3.0, 3.0, 0.0, 0x9090e0ff)], |b| {
            Line::new("Sharp", 6.0, 190.0, 40.0).draw(b);
        });
        casting(b, plain, &[shadow(-4.0, -4.0, 5.0, 0x000000c0)], |b| {
            fill(b, 0xe0e0ffff, Rect::new(180.0, 160.0, 260.0, 220.0));
        });
    })
}

// ------------------------------------------------------------ rendering

fn writer() -> PdfWriter {
    let mut w = PdfWriter::new();
    w.add_font(FontRef(0), font());
    let descriptor = ImageDescriptor::new(8, 8, otf_pixels::PixelFormat::Rgba8).unwrap();
    w.add_image(
        ImageRef(0),
        Image::from_raw(descriptor, straight()).unwrap(),
    )
    .unwrap();
    w
}

fn write(scene: &Scene) -> Vec<u8> {
    let mut w = writer();
    w.add_scene(scene, Size::new(f64::from(SIZE.0), f64::from(SIZE.1)))
        .unwrap();
    w.finish().unwrap().save(&SaveOptions::default()).unwrap()
}

/// 2D-Engine's render on white, at `k` pixels per CSS pixel, as RGB.
fn engine(scene: &Scene, k: u32) -> Vec<u8> {
    let (w, h) = (SIZE.0 * k, SIZE.1 * k);
    let mut pixmap = Pixmap::new(w, h, PixelFormat::Rgba8Premul);
    let mut params = RenderParams::new(w, h);
    params.base_color = Color::WHITE;
    params.transform = Affine::scale(f64::from(k));
    let fonts = [font()];
    params.fonts = Some(&fonts);
    let pixels = premultiplied();
    let images = [ImageView::new(&pixels, 8, 8, PixelFormat::Rgba8Premul)];
    params.images = Some(&images);
    CpuRenderer::new()
        .render(scene, &mut pixmap.as_target(), &params)
        .unwrap();
    let data = pixmap.data().as_chunks::<4>().0;
    data.iter().flat_map(|p| [p[0], p[1], p[2]]).collect()
}

#[derive(Clone, Copy, Debug)]
enum Reader {
    /// Poppler's Splash.
    Splash,
    /// Poppler's Cairo.
    Cairo,
    Ghostscript,
}

/// `bytes` rendered at `k` pixels per CSS pixel, as RGB; `None` when the
/// tool is not installed, unless tools are required.
fn render(bytes: &[u8], name: &str, reader: Reader, k: u32) -> Option<Vec<u8>> {
    let dir = std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("effects");
    std::fs::create_dir_all(&dir).unwrap();
    let pdf = dir.join(format!("{name}.pdf"));
    std::fs::write(&pdf, bytes).unwrap();
    let png = dir.join(format!("{name}-{reader:?}.png"));
    let dpi = (96 * k).to_string();
    let mut command = match reader {
        Reader::Splash | Reader::Cairo => {
            let mut c = Command::new(match reader {
                Reader::Splash => "pdftoppm",
                _ => "pdftocairo",
            });
            c.args(["-png", "-singlefile", "-r", &dpi]).arg(&pdf);
            c.arg(png.with_extension(""));
            c
        }
        Reader::Ghostscript => {
            let mut c = Command::new("gs");
            c.args(["-q", "-dBATCH", "-dNOPAUSE", "-dSAFER", "-sDEVICE=png16m"])
                .args(["-dTextAlphaBits=4", "-dGraphicsAlphaBits=4"])
                .arg(format!("-r{dpi}"))
                .arg(format!("-sOutputFile={}", png.display()))
                .arg(&pdf);
            c
        }
    };
    let out = match command.output() {
        Ok(out) => out,
        Err(_) if std::env::var_os("OTF_PDF_REQUIRE_TOOLS").is_none() => return None,
        Err(e) => panic!("{reader:?}: {e}"),
    };
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success() && said.is_empty(),
        "{reader:?} on {name}: {said}"
    );
    let image = Image::open(png).unwrap();
    let d = image.descriptor().unwrap();
    assert_eq!((d.width, d.height), (SIZE.0 * k, SIZE.1 * k));
    let rgb = image
        .to_pixel_format(otf_pixels::PixelFormat::Rgb8)
        .output(Format::Raw, EncodeOptions::default())
        .bytes()
        .unwrap();
    Some(rgb)
}

/// The largest difference of any channel, away from edges and anywhere, and
/// where. An edge is where the engine's render changes by more than 24 codes
/// within a pixel: there antialiasing differs from reader to reader.
fn difference(ours: &[u8], engine: &[u8], k: u32) -> [(u8, (u32, u32)); 2] {
    let (w, h) = ((SIZE.0 * k) as usize, (SIZE.1 * k) as usize);
    let mut worst = [(0, (0, 0)); 2];
    for y in 0..h {
        for x in 0..w {
            let at = |x: usize, y: usize, c: usize| engine[(y * w + x) * 3 + c];
            let mut edge = false;
            let mut d = 0;
            for c in 0..3 {
                let near = (y.saturating_sub(1)..(y + 2).min(h))
                    .flat_map(|y| (x.saturating_sub(1)..(x + 2).min(w)).map(move |x| (x, y)))
                    .map(|(x, y)| at(x, y, c));
                let (lo, hi) = near.fold((255, 0), |(l, h), v| (v.min(l), v.max(h)));
                edge |= hi - lo > 24;
                d = d.max(ours[(y * w + x) * 3 + c].abs_diff(at(x, y, c)));
            }
            let place = (x as u32, y as u32);
            if !edge && d > worst[0].0 {
                worst[0] = (d, place);
            }
            if d > worst[1].0 {
                worst[1] = (d, place);
            }
        }
    }
    worst
}

/// How far a render may be from the engine's: away from edges, anywhere,
/// and on average.
struct Within {
    inside: u8,
    edge: u8,
    mean: f64,
}

#[track_caller]
fn matches(name: &str, scene: &Scene, bytes: &[u8], reader: Reader, k: u32, within: &Within) {
    let Some(ours) = render(bytes, &format!("{name}-{k}"), reader, k) else {
        return;
    };
    let engine = engine(scene, k);
    let [inside, edge] = difference(&ours, &engine, k);
    let sum: u64 = ours
        .iter()
        .zip(&engine)
        .map(|(a, b)| u64::from(a.abs_diff(*b)))
        .sum();
    let mean = sum as f64 / engine.len() as f64;
    assert!(
        inside.0 <= within.inside && edge.0 <= within.edge && mean <= within.mean,
        "{name} by {reader:?} at {k}x: {inside:?} away from edges, {edge:?} on them, {mean:.3} on average"
    );
}

/// Glyphs' and curves' edges are antialiased differently by every renderer,
/// so there only the average is held.
const ANY: u8 = 255;

#[test]
fn blend_modes_render_as_the_engine_does() {
    let (scene, tight) = (
        blends(),
        Within {
            inside: 2,
            edge: 6,
            mean: 0.5,
        },
    );
    let bytes = write(&scene);
    matches("blends", &scene, &bytes, Reader::Cairo, 1, &tight);
    matches("blends", &scene, &bytes, Reader::Ghostscript, 1, &tight);
    let loose = Within {
        inside: 4,
        edge: 32,
        mean: 1.0,
    };
    matches("blends", &scene, &bytes, Reader::Splash, 2, &loose);
}

/// Both of Poppler's backends blend what is in a knockout group that is not
/// isolated wrongly, so all four kinds are compared with Ghostscript and
/// the others with Cairo.
#[test]
fn groups_render_as_the_engine_does() {
    let exact = Within {
        inside: 1,
        edge: 1,
        mean: 0.1,
    };
    let scene = groups(&[(false, false), (true, false), (false, true), (true, true)]);
    let bytes = write(&scene);
    matches("groups", &scene, &bytes, Reader::Ghostscript, 1, &exact);
    let scene = groups(&[(false, false), (true, false), (true, true)]);
    let bytes = write(&scene);
    matches("groups-poppler", &scene, &bytes, Reader::Cairo, 1, &exact);
}

#[test]
fn text_modes_render_as_the_engine_does() {
    let scene = text_modes();
    let bytes = write(&scene);
    let within = |mean| Within {
        inside: 2,
        edge: ANY,
        mean,
    };
    matches("text-modes", &scene, &bytes, Reader::Cairo, 2, &within(0.6));
    matches(
        "text-modes",
        &scene,
        &bytes,
        Reader::Splash,
        2,
        &within(1.6),
    );
}

#[test]
fn text_clips_render_as_the_engine_does() {
    let scene = text_clips();
    let bytes = write(&scene);
    // The rim of a thin letter is all edge.
    let within = Within {
        inside: 20,
        edge: ANY,
        mean: 0.4,
    };
    matches("text-clips", &scene, &bytes, Reader::Cairo, 2, &within);
}

#[test]
fn patterns_render_as_the_engine_does() {
    let scene = patterns();
    let bytes = write(&scene);
    let within = |inside, mean| Within {
        inside,
        edge: ANY,
        mean,
    };
    matches(
        "patterns",
        &scene,
        &bytes,
        Reader::Cairo,
        2,
        &within(2, 0.2),
    );
    // Splash draws the thin cross of the t a little lighter.
    matches(
        "patterns",
        &scene,
        &bytes,
        Reader::Splash,
        2,
        &within(32, 0.7),
    );
}

#[test]
fn soft_masks_render_as_the_engine_does() {
    let scene = masks();
    let bytes = write(&scene);
    let within = |mean| Within {
        inside: 2,
        edge: ANY,
        mean,
    };
    matches("masks", &scene, &bytes, Reader::Cairo, 2, &within(0.2));
    matches("masks", &scene, &bytes, Reader::Splash, 2, &within(0.7));
}

/// The density is sampled at 150 dpi (D49), so the shadow of thin letters
/// is a little softer than the engine's at twice the resolution of a screen.
#[test]
fn drop_shadows_render_as_the_engine_does() {
    let scene = drop_shadows();
    let bytes = write(&scene);
    let within = |inside, mean| Within {
        inside,
        edge: ANY,
        mean,
    };
    let (cairo, splash) = (Reader::Cairo, Reader::Splash);
    matches("drop-shadows", &scene, &bytes, cairo, 1, &within(6, 1.0));
    matches("drop-shadows", &scene, &bytes, splash, 2, &within(20, 1.6));
    // At the resolution drawn, closer: the letters' antialiasing is left.
    let mut w = writer();
    w.set_shadow_resolution(288.0).unwrap();
    let bytes = finish(w, &scene);
    matches(
        "drop-shadows-288",
        &scene,
        &bytes,
        cairo,
        2,
        &within(16, 0.6),
    );
}

// ------------------------------------------------------------ read back

fn finish(mut w: PdfWriter, scene: &Scene) -> Vec<u8> {
    w.add_scene(scene, Size::new(f64::from(SIZE.0), f64::from(SIZE.1)))
        .unwrap();
    w.finish().unwrap().save(&SaveOptions::default()).unwrap()
}

fn open(bytes: &[u8]) -> Document {
    Document::open(bytes.to_vec(), OpenOptions::default()).unwrap()
}

/// Every dictionary and stream in the file, direct ones included.
fn dicts(doc: &Document) -> Vec<Dict> {
    let mut out = Vec::new();
    let mut stack: Vec<Object> = doc
        .store()
        .object_ids()
        .into_iter()
        .map(|id| (*doc.store().get(id).unwrap()).clone())
        .collect();
    while let Some(object) = stack.pop() {
        let dict = match object {
            Object::Dict(d) => d,
            Object::Stream(s) => s.dict,
            Object::Array(items) => {
                stack.extend(items);
                continue;
            }
            _ => continue,
        };
        stack.extend(dict.iter().map(|(_, v)| v.clone()));
        out.push(dict);
    }
    out
}

fn named<'d>(dicts: &'d [Dict], key: &[u8], name: &str) -> Vec<&'d Dict> {
    dicts
        .iter()
        .filter(|d| d.get_name(key) == Some(name.as_bytes()))
        .collect()
}

/// The page's content, decoded.
fn content(doc: &Document) -> String {
    let page = &doc.pages().unwrap()[0];
    let Object::Stream(s) = doc.store().resolve(page.dict.get(b"Contents").unwrap()) else {
        panic!("no content");
    };
    let data = doc.store().decode_stream(&s).unwrap().data;
    String::from_utf8_lossy(&data).into_owned()
}

fn count(content: &str, operator: &str) -> usize {
    content
        .split_whitespace()
        .collect::<Vec<_>>()
        .windows(operator.split(' ').count())
        .filter(|w| w.join(" ") == operator)
        .count()
}

#[test]
fn every_blend_mode_is_in_the_file() {
    let doc = open(&write(&blends()));
    let dicts = dicts(&doc);
    let mut found: Vec<String> = dicts
        .iter()
        .filter_map(|d| d.get_name(b"BM"))
        .map(|n| String::from_utf8_lossy(n).into_owned())
        .collect();
    found.sort();
    found.dedup();
    // SrcOver is Normal, what the state starts with, so it is not named.
    assert_eq!(
        found,
        [
            "Color",
            "ColorBurn",
            "ColorDodge",
            "Darken",
            "Difference",
            "Exclusion",
            "HardLight",
            "Hue",
            "Lighten",
            "Luminosity",
            "Multiply",
            "Overlay",
            "Saturation",
            "Screen",
            "SoftLight",
        ]
    );
    let page = &doc.pages().unwrap()[0].dict;
    let group = doc
        .store()
        .resolve_dict(page.get(b"Group").unwrap())
        .unwrap();
    assert_eq!(group.get_name(b"CS"), Some(&b"DeviceRGB"[..]));
}

#[test]
fn groups_say_isolated_and_knockout() {
    for (isolated, knockout) in [(false, false), (true, false), (false, true), (true, true)] {
        let scene = scene(|b| {
            let options = LayerOptions {
                isolated,
                knockout,
                alpha: 0.5,
                ..LayerOptions::default()
            };
            layer(b, options, |b| fill(b, 0xff, Rect::new(0.0, 0.0, 9.0, 9.0)));
        });
        let doc = open(&write(&scene));
        let dicts = dicts(&doc);
        let forms = named(&dicts, b"Subtype", "Form");
        assert_eq!(forms.len(), 1);
        let group = doc
            .store()
            .resolve_dict(forms[0].get(b"Group").unwrap())
            .unwrap();
        let flag = |key: &[u8]| group.get(key).and_then(|v| v.as_bool()).unwrap_or(false);
        assert_eq!((flag(b"I"), flag(b"K")), (isolated, knockout));
        assert_eq!(group.get_name(b"S"), Some(&b"Transparency"[..]));
        assert_eq!(group.get_name(b"CS"), Some(&b"DeviceRGB"[..]));
    }
}

/// A linear-light scene leaves the space to the viewer, as before (D50).
#[test]
fn linear_scenes_name_no_space() {
    let mut scene = Scene::with_unit(SceneUnit::Pixel);
    let mut b = SceneBuilder::new(&mut scene);
    let options = LayerOptions {
        blend: BlendMode::Screen,
        ..LayerOptions::default()
    };
    layer(&mut b, options, |b| {
        fill(b, 0x336699ff, Rect::new(0.0, 0.0, 9.0, 9.0));
    });
    b.finish().unwrap();
    let doc = open(&write(&scene));
    let dicts = dicts(&doc);
    let groups = named(&dicts, b"S", "Transparency");
    assert_eq!(groups.len(), 1);
    assert!(!groups[0].contains_key(b"CS"));
    assert!(!doc.pages().unwrap()[0].dict.contains_key(b"Group"));
}

#[test]
fn every_text_mode_is_in_the_file() {
    let content = content(&open(&write(&text_modes())));
    // 0 is where a text state starts, and what it goes back to after a clip.
    for mode in 1..=7 {
        assert_eq!(
            count(&content, &format!("{mode} Tr")),
            1,
            "{mode}\n{content}"
        );
    }
    assert_eq!(count(&content, "BT"), 8);
}

#[test]
fn text_is_read_once_whatever_draws_it() {
    let scene = scene(|b| {
        Line::new("scanned words", 10.0, 30.0, 20.0)
            .mode(TextRenderMode::Invisible)
            .draw(b);
        let mut twice = Line::new("two passes", 10.0, 60.0, 20.0).mode(TextRenderMode::FillStroke);
        twice.stroke = Some((StrokeStyle::new(1.0), Paint::hex(0x00000080)));
        twice.draw(b);
        for (y, text) in [(90.0, "clipped"), (120.0, "emboldened")] {
            let mut line = Line::new(text, 10.0, y, 20.0).mode(TextRenderMode::Clip);
            line.bold = if y > 100.0 { 0.03 } else { 0.0 };
            line.draw(b);
            Line::new("beside", 150.0, y, 20.0)
                .mode(TextRenderMode::Clip)
                .draw(b);
            b.push_text_clip().unwrap();
            fill(b, 0x3366ccff, Rect::new(0.0, 0.0, 240.0, 200.0));
            b.pop_layer().unwrap();
        }
        casting(
            b,
            LayerOptions::default(),
            &[shadow(1.0, 1.0, 1.0, 0x000000ff)],
            |b| Line::new("shadowed", 10.0, 150.0, 20.0).draw(b),
        );
    });
    let bytes = write(&scene);
    let expected = "scanned words two passes clipped beside emboldened beside shadowed";
    let words = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ");
    let doc = open(&bytes);
    let ours = TextExtractor::new(&doc).page(0).unwrap();
    assert_eq!(words(&ours.text()), expected);
    let path = std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("effects-text.pdf");
    std::fs::write(&path, &bytes).unwrap();
    match Command::new("pdftotext").arg(&path).arg("-").output() {
        Ok(out) => assert_eq!(words(&String::from_utf8(out.stdout).unwrap()), expected),
        Err(_) if std::env::var_os("OTF_PDF_REQUIRE_TOOLS").is_none() => {}
        Err(e) => panic!("pdftotext: {e}"),
    }
}

#[test]
fn patterns_are_in_the_file_once() {
    let scene = patterns();
    let mut w = writer();
    let size = Size::new(f64::from(SIZE.0), f64::from(SIZE.1));
    w.add_scene(&scene, size).unwrap();
    w.add_scene(&scene, size).unwrap();
    let bytes = w.finish().unwrap().save(&SaveOptions::default()).unwrap();
    let dicts = dicts(&open(&bytes));
    let found: Vec<&Dict> = dicts
        .iter()
        .filter(|d| d.get(b"PatternType").and_then(|v| v.as_int()) == Some(1))
        .collect();
    // Coloured, moved, moved with the text it fills, stencil, the one with
    // gaps, and the one inside it; the second page brings none.
    assert_eq!(found.len(), 6);
    for pattern in &found {
        assert_eq!(pattern.get(b"PaintType").and_then(|v| v.as_int()), Some(1));
        assert_eq!(pattern.get(b"BBox").unwrap().as_array().unwrap().len(), 4);
        assert!(pattern.contains_key(b"Resources") && pattern.contains_key(b"Matrix"));
    }
    let steps: Vec<_> = found
        .iter()
        .map(|p| [b"XStep", b"YStep"].map(|k| p.get(k).and_then(|v| v.as_f64()).unwrap()))
        .collect();
    assert_eq!(steps.iter().filter(|s| **s == [20.0, 16.0]).count(), 1);
    assert_eq!(steps.iter().filter(|s| **s == [12.0, 12.0]).count(), 5);
}

#[test]
fn a_pattern_nothing_can_show_is_refused() {
    let scene = scene(|b| {
        let pattern = stripe_tile(b, false);
        let transform = b
            .intern_transform(Affine::new([1.0, 0.0, 1.0, 0.0, 0.0, 0.0]))
            .unwrap();
        let color = None;
        paint(
            b,
            &Paint::Pattern {
                pattern,
                transform,
                color,
            },
            &path(Rect::new(0.0, 0.0, 9.0, 9.0)),
        );
    });
    let err = writer().add_scene(&scene, Size::new(9.0, 9.0)).unwrap_err();
    assert!(matches!(err, Error::Unsupported(m) if m.contains("singular")));
}

#[test]
fn soft_masks_say_what_they_measure() {
    let dicts = dicts(&open(&write(&masks())));
    let masks = named(&dicts, b"Type", "Mask");
    let content: Vec<_> = masks
        .iter()
        .map(|m| {
            let backdrop = m.get(b"BC").map(|b| b.as_array().unwrap().len());
            (m.get_name(b"S").unwrap().to_vec(), backdrop)
        })
        .collect();
    // Three of each, and the density of the alpha fade's gradient, which is
    // a luminosity mask that covers all it is asked for and needs no /BC.
    let alpha = content.iter().filter(|c| **c == (b"Alpha".to_vec(), None));
    assert_eq!(alpha.count(), 3, "{content:?}");
    let grey = content
        .iter()
        .filter(|c| **c == (b"Luminosity".to_vec(), Some(1)));
    assert_eq!(grey.count(), 3, "{content:?}");
}

/// A blend in a luminosity mask needs its colours, so there they stay.
#[test]
fn a_mask_with_a_blend_keeps_its_colours() {
    let scene = scene(|b| {
        let area = Rect::new(0.0, 0.0, 50.0, 50.0);
        masked(
            b,
            MaskKind::Luminosity,
            |b| fill(b, 0xff, area),
            |b| {
                fill(b, 0xff8000ff, area);
                let options = LayerOptions {
                    blend: BlendMode::Multiply,
                    ..LayerOptions::default()
                };
                layer(b, options, |b| fill(b, 0x00ff80ff, area));
            },
        );
    });
    let dicts = dicts(&open(&write(&scene)));
    let mask = named(&dicts, b"S", "Luminosity")[0];
    assert_eq!(mask.get(b"BC").unwrap().as_array().unwrap().len(), 3);
}

#[test]
fn a_drop_shadow_is_a_grey_image_under_its_colour() {
    let scene = scene(|b| {
        casting(
            b,
            LayerOptions::default(),
            &[shadow(4.0, 4.0, 2.0, 0x204060ff)],
            |b| paint(b, &Paint::hex(0xffcc00ff), &circle(50.0, 50.0, 20.0)),
        );
    });
    let size = |dpi: f64| {
        let mut w = writer();
        w.set_shadow_resolution(dpi).unwrap();
        let doc = open(&finish(w, &scene));
        let dicts = dicts(&doc);
        let images = named(&dicts, b"Subtype", "Image");
        assert_eq!(images.len(), 1);
        assert_eq!(images[0].get_name(b"ColorSpace"), Some(&b"DeviceGray"[..]));
        images[0].get(b"Width").and_then(|v| v.as_int()).unwrap()
    };
    // 40 px and three sigmas of 2 px a side, at 150 dpi.
    let width = size(150.0);
    assert!((74..=84).contains(&width), "{width}");
    assert!((size(300.0) - 2 * width).abs() <= 4);

    // Over the limit nothing of the page is written, and one inside a
    // pattern counts as well.
    let inside = self::scene(|b| {
        b.push_pattern(&Tiling::new(Rect::new(0.0, 0.0, 60.0, 60.0)))
            .unwrap();
        casting(
            b,
            LayerOptions::default(),
            &[shadow(4.0, 4.0, 2.0, 0x000000ff)],
            |b| fill(b, 0xff, Rect::new(10.0, 10.0, 40.0, 40.0)),
        );
        let pattern = b.pop_pattern().unwrap();
        let tiled = Paint::Pattern {
            pattern,
            transform: TransformRef::NONE,
            color: None,
        };
        paint(b, &tiled, &path(Rect::new(0.0, 0.0, 120.0, 120.0)));
    });
    for scene in [&scene, &inside] {
        let mut w = writer();
        w.set_max_mask_pixels(100);
        let err = w.add_scene(scene, Size::new(200.0, 200.0)).unwrap_err();
        assert!(
            matches!(err, Error::ShadowTooLarge { limit: 100, .. }),
            "{err}"
        );
        assert_eq!(w.page_count(), 0);
        w.set_max_mask_pixels(1 << 20);
        w.add_scene(scene, Size::new(200.0, 200.0)).unwrap();
    }
}

#[test]
fn shadows_of_nothing_are_nothing() {
    let scene = scene(|b| {
        let shadows = [shadow(4.0, 4.0, 2.0, 0x000000ff)];
        casting(b, LayerOptions::default(), &shadows, |_| {});
        casting(b, LayerOptions::default(), &shadows, |b| {
            fill(b, 0xff, Rect::new(900.0, 900.0, 910.0, 910.0));
        });
    });
    let dicts = dicts(&open(&write(&scene)));
    assert!(named(&dicts, b"Subtype", "Image").len() <= 1);
}

#[test]
fn qpdf_finds_nothing_wrong() {
    let all = [
        blends(),
        groups(&[(true, false), (false, true)]),
        text_modes(),
        text_clips(),
        patterns(),
        masks(),
        drop_shadows(),
    ];
    let mut w = writer();
    for scene in &all {
        w.add_scene(scene, Size::new(f64::from(SIZE.0), f64::from(SIZE.1)))
            .unwrap();
    }
    let bytes = w.finish().unwrap().save(&SaveOptions::default()).unwrap();
    let path = std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("effects-all.pdf");
    std::fs::write(&path, bytes).unwrap();
    match Command::new("qpdf").arg("--check").arg(&path).output() {
        Ok(out) => {
            let said = String::from_utf8_lossy(&out.stdout) + String::from_utf8_lossy(&out.stderr);
            assert!(out.status.success(), "{said}");
        }
        Err(_) if std::env::var_os("OTF_PDF_REQUIRE_TOOLS").is_none() => {}
        Err(e) => panic!("qpdf: {e}"),
    }
}
