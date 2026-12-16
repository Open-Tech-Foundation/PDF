//! A "Hello, World!" PDF that grows into a small document: three pages, a
//! generated RGBA image, clickable links and bookmarks, all built with the
//! same public API users get through `otf-pdf`'s `write` module.
//!
//! Run with `cargo run -p otf-pdf-write --example hello_world -- out.pdf`.
//! The optional argument is the output path (`hello-world.pdf` by default).

use std::error::Error;

use otf_fonts::{Font, LayoutOptions, Shaper, Variations, layout};
use otf_pdf_doc::{Info, SaveOptions};
use otf_pdf_write::geom::{Affine, Path, Point, Rect, Size, Vec2};
use otf_pdf_write::scene::{
    Dash, FillRule, FontIdentity, FontRef, Glyph, GlyphOptions, ImageRef, Paint, Sampling, Scene,
    SceneBuilder, SceneUnit, SourceText, StrokeStyle,
};
use otf_pdf_write::{Bookmark, PdfWriter, Target};
use otf_pixels::{Image, ImageDescriptor, PixelFormat};

/// A4 in millimetres.
const PAGE: Size = Size::new(210.0, 297.0);
/// The generated image, in pixels and on the page.
const IMAGE_PX: u32 = 64;
const IMAGE_MM: f64 = 60.0;

/// Lays `text` out at `size` (scene units, here millimetres) and draws every
/// shaped run into `b`, carrying its source text so it can be searched and
/// copied out of the finished PDF.
fn draw_text(
    b: &mut SceneBuilder<'_>,
    font: &Font,
    text: &str,
    size: f32,
    origin: (f64, f64),
    paint: &Paint,
) -> Result<(), Box<dyn Error>> {
    let shaper = Shaper::new(font, &Variations::new())?;
    let laid = layout(&[shaper], text, &LayoutOptions::new(size))?;
    if !laid.missing.is_empty() {
        return Err(format!("font does not cover: {:?}", laid.missing).into());
    }
    let at = Affine::translate(Vec2::new(origin.0, origin.1));
    for run in laid.lines.iter().flat_map(|line| &line.runs) {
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
            FontRef(0),
            size,
            at,
            paint,
            &glyphs,
            GlyphOptions::default(),
            Some(SourceText::with_clusters(source, &clusters)),
        )?;
    }
    Ok(())
}

/// Fills `rect` with `colour`.
fn fill(b: &mut SceneBuilder<'_>, rect: Rect, colour: u32) -> Result<(), Box<dyn Error>> {
    let mut path = Path::builder();
    path.rect(rect);
    let path = path.finish();
    b.fill(
        FillRule::NonZero,
        Affine::IDENTITY,
        &Paint::hex(colour),
        &path,
    )?;
    Ok(())
}

/// A 64 × 64 RGBA gradient: blue to pink, opaque to mostly transparent.
fn gradient() -> Result<Image, Box<dyn Error>> {
    let mut pixels = Vec::with_capacity((IMAGE_PX * IMAGE_PX * 4) as usize);
    let lerp = |from: u8, to: u8, t: f32| -> u8 {
        (f32::from(from) + (f32::from(to) - f32::from(from)) * t).round() as u8
    };
    for y in 0..IMAGE_PX {
        for x in 0..IMAGE_PX {
            let t = (x + y) as f32 / (2 * (IMAGE_PX - 1)) as f32;
            pixels.extend([
                lerp(0x1e, 0xd2, t),
                lerp(0x66, 0x0f, t),
                lerp(0xf5, 0x39, t),
                lerp(255, 40, t),
            ]);
        }
    }
    let descriptor = ImageDescriptor::new(IMAGE_PX, IMAGE_PX, PixelFormat::Rgba8)?;
    Ok(Image::from_raw(descriptor, pixels)?)
}

/// Adds a millimetre-sized page drawn by `draw`.
fn add_page(
    writer: &mut PdfWriter,
    fonts: &[Font],
    draw: impl FnOnce(&mut SceneBuilder<'_>) -> Result<(), Box<dyn Error>>,
) -> Result<(), Box<dyn Error>> {
    let mut scene = Scene::with_unit(SceneUnit::Millimeter);
    let mut b = SceneBuilder::new(&mut scene);
    // Record each font the writer is given, under the same handle, so the
    // scene names the faces it was built with (2D-Engine D-97).
    for (i, font) in fonts.iter().enumerate() {
        b.add_font(
            FontRef(i as u32),
            FontIdentity::new(font.fingerprint(), font.index()),
        )?;
    }
    draw(&mut b)?;
    b.finish()?;
    writer.add_scene(&scene, PAGE)?;
    Ok(())
}

/// Builds the whole document and returns its bytes.
pub fn build() -> Result<Vec<u8>, Box<dyn Error>> {
    let bundled = otf_fonts_bundled::FONTS
        .first()
        .ok_or("otf-fonts-bundled ships no fonts")?;
    let font = Font::from_bytes(bundled.data.into(), 0)?;

    let mut writer = PdfWriter::new();
    writer.add_font(FontRef(0), font.clone());
    writer.add_image(ImageRef(0), gradient()?)?;

    let blue = Paint::hex(0x1e66f5ff);
    let white = Paint::hex(0xffffffff);
    let faint_white = Paint::hex(0xffffffe0);
    let ink = Paint::hex(0x1c1c1cff);
    let grey = Paint::hex(0x6c6f85ff);

    // Page 1: the cover, with the image and a link to the website.
    add_page(&mut writer, std::slice::from_ref(&font), |b| {
        fill(b, Rect::new(0.0, 0.0, 210.0, 70.0), 0x1e66f5ff)?;
        draw_text(b, &font, "Hello, World!", 16.0, (20.0, 16.0), &white)?;
        draw_text(
            b,
            &font,
            "A PDF generated with otf-pdf.",
            6.0,
            (20.0, 46.0),
            &faint_white,
        )?;
        draw_text(
            b,
            &font,
            "Three pages, an embedded image, clickable links and bookmarks.",
            5.5,
            (20.0, 90.0),
            &ink,
        )?;
        draw_text(b, &font, "Generated image:", 4.5, (20.0, 112.0), &grey)?;
        b.draw_image(
            ImageRef(0),
            Affine::scale(IMAGE_MM / f64::from(IMAGE_PX)).then_translate(Vec2::new(20.0, 120.0)),
            Sampling::Bilinear,
            1.0,
        )?;
        draw_text(
            b,
            &font,
            "A 64\u{d7}64 RGBA gradient, embedded with a soft mask.",
            4.5,
            (20.0, 186.0),
            &grey,
        )?;
        draw_text(b, &font, "Next page >", 6.0, (20.0, 265.0), &blue)?;
        Ok(())
    })?;

    // Page 2: colour swatches and internal links in both directions.
    add_page(&mut writer, std::slice::from_ref(&font), |b| {
        draw_text(b, &font, "Page Two", 14.0, (20.0, 25.0), &blue)?;
        draw_text(
            b,
            &font,
            "This page shows internal links: back to the cover, and on to the end.",
            5.5,
            (20.0, 50.0),
            &ink,
        )?;
        for (i, (colour, label)) in [
            (0x1e66f5ff, "Blue"),
            (0xd20f39ff, "Red"),
            (0x40a02bff, "Green"),
            (0xdf8e1dff, "Yellow"),
        ]
        .into_iter()
        .enumerate()
        {
            let x = 20.0 + i as f64 * 42.0;
            fill(b, Rect::new(x, 90.0, x + 34.0, 114.0), colour)?;
            draw_text(b, &font, label, 4.5, (x, 122.0), &grey)?;
        }
        draw_text(b, &font, "< Back to the cover", 6.0, (20.0, 160.0), &ink)?;
        draw_text(b, &font, "On to the end >", 6.0, (20.0, 185.0), &ink)?;
        Ok(())
    })?;

    // Page 3: the end, linking back to the start.
    add_page(&mut writer, std::slice::from_ref(&font), |b| {
        draw_text(b, &font, "The End", 18.0, (20.0, 40.0), &blue)?;
        draw_text(
            b,
            &font,
            "Made with otf-pdf \u{2014} scenes in, PDF out.",
            6.0,
            (20.0, 75.0),
            &ink,
        )?;
        draw_text(b, &font, "< Back to the start", 6.0, (20.0, 110.0), &ink)?;
        let mut style = StrokeStyle::new(0.4);
        style.dash = Some(Dash::new(&[2.0, 1.0], 0.0));
        let mut rule = Path::builder();
        rule.move_to(Point::new(20.0, 95.0));
        rule.line_to(Point::new(190.0, 95.0));
        b.stroke(&style, Affine::IDENTITY, &grey, &rule.finish())?;
        Ok(())
    })?;

    // Links are in page units, covering what the page draws.
    writer.add_link(
        0,
        Rect::new(20.0, 120.0, 20.0 + IMAGE_MM, 120.0 + IMAGE_MM),
        Target::uri("https://opentechf.org"),
    )?;
    writer.add_link(0, Rect::new(20.0, 258.0, 80.0, 272.0), Target::page(1))?;
    writer.add_link(1, Rect::new(20.0, 153.0, 90.0, 167.0), Target::page(0))?;
    writer.add_link(
        1,
        Rect::new(20.0, 178.0, 80.0, 192.0),
        Target::page_at(2, Point::new(0.0, 30.0)),
    )?;
    writer.add_link(2, Rect::new(20.0, 103.0, 90.0, 117.0), Target::page(0))?;

    writer.set_bookmarks(vec![
        Bookmark::new("Hello", Target::page(0)),
        Bookmark::new("Reading", Target::page(1)).with_children(vec![
            Bookmark::new("Page two", Target::page(1)),
            Bookmark::new("The end", Target::page(2)),
        ]),
        Bookmark::new("Open Tech Foundation", Target::uri("https://opentechf.org")),
    ]);

    let mut doc = writer.finish()?;
    doc.set_info(&Info {
        title: Some("Hello, World!".to_string()),
        author: Some("otf-pdf example".to_string()),
        subject: Some("Three pages with an image, links and bookmarks".to_string()),
        creator: Some("otf-pdf example".to_string()),
        ..Info::default()
    })?;
    Ok(doc.save(&SaveOptions::default())?)
}

fn main() -> Result<(), Box<dyn Error>> {
    let out = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "hello-world.pdf".to_string());
    let bytes = build()?;
    std::fs::write(&out, &bytes)?;
    println!("wrote {out} ({} bytes)", bytes.len());
    Ok(())
}
