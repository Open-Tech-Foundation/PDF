//! The vector_print example, end to end: paths, gradients, alpha, spot
//! colours, print boxes and images, checked in structure, through poppler's
//! `pdfinfo`, and in the rendered pixels.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

#[allow(dead_code)] // the example's `main` is not used here
#[path = "../examples/vector_print.rs"]
mod vector_print;

use std::process::Command;

use otf_pdf_doc::Document;
use otf_pdf_syntax::{Dict, Object, OpenOptions};
use otf_pdf_text::TextExtractor;

const MM: f64 = 72.0 / 25.4;

fn open(bytes: &[u8]) -> Document {
    Document::open(bytes.to_vec(), OpenOptions::default()).unwrap()
}

fn content(doc: &Document, index: usize) -> String {
    let page = &doc.pages().unwrap()[index];
    let Object::Stream(stream) = doc.store().resolve(page.dict.get(b"Contents").unwrap()) else {
        panic!("no content stream");
    };
    String::from_utf8_lossy(&doc.store().decode_stream(&stream).unwrap().data).into_owned()
}

fn resource(doc: &Document, index: usize, key: &[u8]) -> Option<Dict> {
    let page = &doc.pages().unwrap()[index];
    let resources = doc.store().resolve_dict(page.dict.get(b"Resources")?)?;
    doc.store().resolve_dict(resources.get(key)?)
}

fn numbers(o: Option<&Object>) -> Vec<f64> {
    let Some(Object::Array(a)) = o else {
        panic!("not an array: {o:?}");
    };
    a.iter()
        .map(|v| match v {
            Object::Real(r) => *r,
            Object::Int(i) => *i as f64,
            other => panic!("{other:?}"),
        })
        .collect()
}

fn close(actual: &[f64], expected: &[f64]) -> bool {
    actual.len() == expected.len()
        && actual
            .iter()
            .zip(expected)
            .all(|(a, e)| (a - e).abs() < 0.02)
}

fn page_text(doc: &Document) -> Vec<String> {
    let extractor = TextExtractor::new(doc);
    (0..doc.page_count().unwrap())
        .map(|i| extractor.page(i).unwrap().text())
        .collect()
}

#[test]
fn four_pages_with_text_and_print_boxes() {
    let bytes = vector_print::build().unwrap();
    let doc = open(&bytes);
    assert_eq!(doc.page_count().unwrap(), 4);

    let text = page_text(&doc);
    for (index, expected) in [
        (0, "Vector chart"),
        (0, "NonZero"),
        (0, "EvenOdd"),
        (1, "Paint"),
        (1, "PANTONE 123 C"),
        (2, "Print production"),
        (2, "Art box: 170 x 208 mm"),
        (3, "Images"),
        (3, "Image paint through a pentagram"),
    ] {
        assert!(
            text[index].contains(expected),
            "page {index}: {expected:?} missing from {:?}",
            text[index]
        );
    }

    // Three A4 pages and one 216 × 303 mm page with bleed.
    let pages = doc.pages().unwrap();
    for index in [0, 1, 3] {
        let page = &pages[index];
        assert!((page.media_box.urx - 210.0 * MM).abs() < 0.01, "{index}");
        assert!((page.media_box.ury - 297.0 * MM).abs() < 0.01, "{index}");
    }
    assert!((pages[2].media_box.urx - 216.0 * MM).abs() < 0.01);
    assert!((pages[2].media_box.ury - 303.0 * MM).abs() < 0.01);

    // y up in PDF space: a box `bottom` mm from the top starts at
    // (303 - bottom) mm.
    let media = [0.0, 0.0, 216.0, 303.0].map(|v| v * MM);
    let bleed = [0.0, 0.0, 216.0, 303.0].map(|v| v * MM);
    let trim = [3.0, 3.0, 213.0, 300.0].map(|v| v * MM);
    let art = [23.0, 23.0, 193.0, 231.0].map(|v| v * MM);
    let dict = &pages[2].dict;
    assert!(close(&numbers(dict.get(b"MediaBox")), &media));
    assert!(close(&numbers(dict.get(b"CropBox")), &bleed));
    assert!(close(&numbers(dict.get(b"BleedBox")), &bleed));
    assert!(close(&numbers(dict.get(b"TrimBox")), &trim));
    assert!(close(&numbers(dict.get(b"ArtBox")), &art));

    let outline = doc.outlines().unwrap();
    let titles: Vec<&str> = outline.iter().map(|o| o.title.as_str()).collect();
    assert_eq!(titles, ["Chart", "Paint", "Print production", "Images"]);
    assert_eq!(
        doc.info().title.as_deref(),
        Some("Vector graphics and print production")
    );
}

#[test]
fn graphics_operators_and_resources_are_written() {
    let bytes = vector_print::build().unwrap();
    let doc = open(&bytes);

    // Chart: cubic curves, a dash pattern, both fill operators and strokes.
    let chart = content(&doc, 0);
    for needle in [" c\n", " d\n", "f\n", "f*\n", "S\n"] {
        assert!(chart.contains(needle), "{needle:?} missing in {chart}");
    }

    // Paint: pattern colour, a transparency group for the clipped layer,
    // and the clip path in the parent stream.
    let paint = content(&doc, 1);
    for needle in ["/Pattern cs", " scn", "W\nn", "Do"] {
        assert!(paint.contains(needle), "{needle:?} missing in {paint}");
    }

    // A spot colour is a /Separation with its name.
    let spaces = resource(&doc, 1, b"ColorSpace").expect("a ColorSpace resource");
    let mut spot = false;
    for (_, space) in spaces.iter() {
        if let Object::Array(parts) = doc.store().resolve(space) {
            spot |= parts.first() == Some(&Object::Name("Separation".into()))
                && parts.get(1) == Some(&Object::Name("PANTONE 123 C".into()));
        }
    }
    assert!(spot, "no PANTONE 123 C separation");

    // Overprint mode 1 and a luminosity soft mask each get an ExtGState.
    let states = resource(&doc, 1, b"ExtGState").expect("an ExtGState resource");
    let mut overprint = false;
    let mut mask = false;
    for (_, state) in states.iter() {
        let state = doc.store().resolve_dict(state).unwrap();
        overprint |= state.get(b"op") == Some(&Object::Bool(true))
            && state.get(b"OPM") == Some(&Object::Int(1));
        mask |= state.get(b"SMask").is_some();
    }
    assert!(overprint, "no overprint state");
    assert!(mask, "no soft-mask state");

    // Gradients are type 2 shading patterns.
    let patterns = resource(&doc, 1, b"Pattern").expect("a Pattern resource");
    let mut shaded = 0;
    for (_, pattern) in patterns.iter() {
        if let Some(pattern) = doc.store().resolve_dict(pattern)
            && pattern.get(b"PatternType") == Some(&Object::Int(2))
        {
            shaded += 1;
        }
    }
    assert!(shaded >= 4, "only {shaded} shading patterns");

    // Images: drawn three times and painted through the star, each with an
    // alpha soft mask where the samples carry alpha.
    let images = content(&doc, 3);
    assert!(images.matches("Do").count() >= 4, "{images}");
    let xobjects = resource(&doc, 3, b"XObject").expect("an XObject resource");
    let mut masked = false;
    for (_, object) in xobjects.iter() {
        if let Object::Stream(stream) = doc.store().resolve(object)
            && stream.dict.get(b"Subtype") == Some(&Object::Name("Image".into()))
            && stream.dict.get(b"SMask").is_some()
        {
            masked = true;
        }
    }
    assert!(masked, "the RGBA image has no /SMask");
}

/// The page's rendered pixels at 72 dpi, one pixel per point, or `None` when
/// poppler is not installed.
struct Render {
    width: usize,
    pixels: Vec<u8>,
}

impl Render {
    /// The colour at scene point `(x, y)` in millimetres (y down).
    fn at_mm(&self, x: f64, y: f64) -> [u8; 3] {
        let px = (x * MM).round() as usize;
        let py = (y * MM).round() as usize;
        self.at(px, py)
    }

    fn at(&self, x: usize, y: usize) -> [u8; 3] {
        let i = (y * self.width + x) * 3;
        [self.pixels[i], self.pixels[i + 1], self.pixels[i + 2]]
    }
}

fn render(bytes: &[u8], name: &str, page: usize) -> Option<Render> {
    let dir = std::env::temp_dir().join("otf-pdf-write-vector-print");
    std::fs::create_dir_all(&dir).ok()?;
    let path = dir.join(name);
    std::fs::write(&path, bytes).ok()?;
    let page = (page + 1).to_string();
    let out = Command::new("pdftoppm")
        .args(["-r", "72", "-f", &page, "-l", &page, "-singlefile"])
        .arg(&path)
        .output()
        .ok()?;
    assert!(out.status.success(), "pdftoppm failed on {name}");
    // Binary PPM: "P6\n<w> <h>\n255\n" then RGB.
    let data = out.stdout;
    let mut fields = Vec::new();
    let mut i = 0;
    while fields.len() < 4 {
        while data[i].is_ascii_whitespace() {
            i += 1;
        }
        let start = i;
        while !data[i].is_ascii_whitespace() {
            i += 1;
        }
        fields.push(String::from_utf8_lossy(&data[start..i]).into_owned());
    }
    assert_eq!(fields[0], "P6");
    let width: usize = fields[1].parse().unwrap();
    Some(Render {
        width,
        pixels: data[i + 1..].to_vec(),
    })
}

fn near(actual: [u8; 3], expected: [u8; 3], tolerance: u8) -> bool {
    actual
        .iter()
        .zip(expected)
        .all(|(a, e)| a.abs_diff(e) <= tolerance)
}

#[test]
fn fill_rules_clipping_and_alpha_render() {
    let bytes = vector_print::build().unwrap();

    let Some(chart) = render(&bytes, "chart.ppm", 0) else {
        return;
    };
    // The centre of the pentagram is filled by non-zero and hollow by
    // even-odd: one blue, one the page white.
    assert!(
        near(chart.at_mm(52.0, 220.0), [86, 140, 250], 30),
        "{:?}",
        chart.at_mm(52.0, 220.0)
    );
    assert!(
        near(chart.at_mm(112.0, 220.0), [255, 255, 255], 4),
        "{:?}",
        chart.at_mm(112.0, 220.0)
    );

    let Some(paint) = render(&bytes, "paint.ppm", 1) else {
        return;
    };
    // The pad band runs from #1e66f5 to #f5d0ff in sRGB.
    assert!(
        near(paint.at_mm(27.0, 53.0), [33, 103, 245], 14),
        "{:?}",
        paint.at_mm(27.0, 53.0)
    );
    assert!(
        near(paint.at_mm(183.0, 53.0), [242, 207, 255], 14),
        "{:?}",
        paint.at_mm(183.0, 53.0)
    );
    // The clipped group colours the circle and leaves the page white
    // immediately outside it.
    assert!(
        !near(paint.at_mm(148.0, 198.0), [255, 255, 255], 20),
        "{:?}",
        paint.at_mm(148.0, 198.0)
    );
    assert!(
        near(paint.at_mm(105.0, 175.0), [255, 255, 255], 6),
        "{:?}",
        paint.at_mm(105.0, 175.0)
    );
    // The alpha ramp goes from red on the left to the blue field on the
    // right.
    let left = paint.at_mm(115.0, 150.0);
    let right = paint.at_mm(180.0, 150.0);
    assert!(left[0] > left[2] + 60, "{left:?}");
    assert!(right[2] > right[0] + 60, "{right:?}");
    // Device CMYK cyan, through poppler's conversion.
    assert!(
        near(paint.at_mm(121.0, 255.0), [0, 173, 239], 20),
        "{:?}",
        paint.at_mm(121.0, 255.0)
    );
    // Overlapping translucent squares produce a third colour.
    let red = paint.at_mm(32.0, 255.0);
    let overlap = paint.at_mm(47.0, 255.0);
    assert!(
        !near(overlap, red, 20),
        "the overlap is still pure red: {overlap:?}"
    );

    let Some(images) = render(&bytes, "images.ppm", 3) else {
        return;
    };
    for (point, expected) in [
        ((40.0, 66.0), [245, 130, 32]),
        ((80.0, 66.0), [0, 150, 136]),
        ((40.0, 106.0), [211, 15, 57]),
        ((80.0, 106.0), [95, 95, 95]),
    ] {
        assert!(
            near(images.at_mm(point.0, point.1), expected, 8),
            "at {point:?}: {:?}, not {expected:?}",
            images.at_mm(point.0, point.1)
        );
    }
    // The same orange quadrant at 35% is washed out but still orange.
    let fade = images.at_mm(130.0, 66.0);
    assert!(fade[0] > 240 && fade[1] > 190 && fade[2] > 140, "{fade:?}");
    // The image paint reaches the star's centre.
    assert!(
        !near(images.at_mm(142.0, 184.0), [255, 255, 255], 20),
        "{:?}",
        images.at_mm(142.0, 184.0)
    );
    // The translucent quadrant over blue lets blue through.
    let through = images.at_mm(72.0, 228.0);
    assert!(
        through[2] > through[0] + 40 && through[2] < 150,
        "{through:?}"
    );
}

#[test]
fn the_print_page_reaches_the_media_edge() {
    let bytes = vector_print::build().unwrap();
    let Some(print) = render(&bytes, "print.ppm", 2) else {
        return;
    };
    // The navy band and cream field both run into the bleed.
    assert!(
        near(print.at_mm(10.0, 10.0), [30, 27, 75], 6),
        "{:?}",
        print.at_mm(10.0, 10.0)
    );
    assert!(
        near(print.at_mm(108.0, 150.0), [253, 246, 227], 6),
        "{:?}",
        print.at_mm(108.0, 150.0)
    );
    assert!(
        near(print.at_mm(206.0, 288.0), [223, 142, 29], 12),
        "{:?}",
        print.at_mm(206.0, 288.0)
    );
}

#[test]
fn poppler_reads_the_same_boxes() {
    let bytes = vector_print::build().unwrap();
    let dir = std::env::temp_dir().join("otf-pdf-write-vector-print");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("boxes.pdf");
    std::fs::write(&path, &bytes).unwrap();

    let Ok(out) = Command::new("pdfinfo")
        .args(["-box", "-f", "3", "-l", "3"])
        .arg(&path)
        .output()
    else {
        return;
    };
    let info = String::from_utf8_lossy(&out.stdout);
    let read = |name: &str| -> Vec<f64> {
        let line = info
            .lines()
            .find(|l| l.contains(name))
            .unwrap_or_else(|| panic!("no {name} in\n{info}"));
        line.split_once(name)
            .unwrap()
            .1
            .split_whitespace()
            .map(|v| v.parse().unwrap())
            .collect()
    };
    assert!(close(
        &read("MediaBox:"),
        &[0.0, 0.0, 216.0 * MM, 303.0 * MM]
    ));
    assert!(close(
        &read("TrimBox:"),
        &[3.0 * MM, 3.0 * MM, 213.0 * MM, 300.0 * MM]
    ));
    assert!(close(
        &read("ArtBox:"),
        &[23.0 * MM, 23.0 * MM, 193.0 * MM, 231.0 * MM]
    ));

    if let Ok(out) = Command::new("qpdf").arg("--check").arg(&path).output() {
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stdout)
        );
    }
}

#[test]
fn output_is_deterministic() {
    assert_eq!(
        vector_print::build().unwrap(),
        vector_print::build().unwrap()
    );
}
