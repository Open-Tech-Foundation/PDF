//! A realistic one-page invoice, built entirely with the creation API:
//! a vector logo, an item table, subtotal/discount/VAT totals, payment
//! details, live email and website links, and a bookmark.
//!
//! Run with `cargo run -p otf-pdf-write --example invoice -- out.pdf`.
//! The optional argument is the output path (`invoice.pdf` by default).

use std::error::Error;

use otf_fonts::{Align, Font, LayoutOptions, Shaper, Variations, layout};
use otf_pdf_doc::{Info, SaveOptions};
use otf_pdf_write::geom::{Affine, Path, Point, Rect, Size, Vec2};
use otf_pdf_write::scene::{
    FillRule, FontIdentity, FontRef, Glyph, GlyphOptions, Paint, Scene, SceneBuilder, SceneUnit,
    SourceText, StrokeStyle,
};
use otf_pdf_write::{Bookmark, PdfWriter, Target};

/// A4 in millimetres.
const PAGE: Size = Size::new(210.0, 297.0);

const NAVY: u32 = 0x1e1b4bff;
const ACCENT: u32 = 0xe07a1fff;
const INK: u32 = 0x1f2937ff;
const GREY: u32 = 0x6b7280ff;
const LIGHT: u32 = 0xf3f4f6ff;
const WHITE: u32 = 0xffffffff;
const FAINT: u32 = 0xd9daf0ff;

/// The invoice number printed in the header and used as the payment reference.
pub const INVOICE_NO: &str = "INV-2026-0042";
const ISSUE_DATE: &str = "10 Dec 2026";
const DUE_DATE: &str = "9 Jan 2027";

/// One billed line. Amounts are in pence, so the totals are exact.
pub struct Item {
    /// What the client bought.
    pub description: &'static str,
    /// Quantity as shown, such as `"32 h"` or `"1"`.
    pub qty: &'static str,
    /// Unit price in pence.
    pub unit: i64,
    /// VAT rate as a percentage.
    pub vat: i64,
    /// Line total in pence.
    pub amount: i64,
}

/// The five lines the invoice bills.
pub const ITEMS: [Item; 5] = [
    Item {
        description: "Brand identity system",
        qty: "1",
        unit: 480_000,
        vat: 20,
        amount: 480_000,
    },
    Item {
        description: "Website design, five pages",
        qty: "1",
        unit: 320_000,
        vat: 20,
        amount: 320_000,
    },
    Item {
        description: "Front-end implementation",
        qty: "32 h",
        unit: 9_500,
        vat: 20,
        amount: 304_000,
    },
    Item {
        description: "Content migration",
        qty: "12 h",
        unit: 7_500,
        vat: 20,
        amount: 90_000,
    },
    Item {
        description: "Print production, 500 brochures",
        qty: "500",
        unit: 120,
        vat: 20,
        amount: 60_000,
    },
];

/// Sum of the line amounts, in pence.
pub const SUBTOTAL: i64 = 1_254_000;
/// Five percent off, in pence.
pub const DISCOUNT: i64 = 62_700;
/// Subtotal less the discount.
pub const NET: i64 = SUBTOTAL - DISCOUNT;
/// VAT at 20 % of net.
pub const VAT: i64 = 238_260;
/// Net plus VAT.
pub const TOTAL: i64 = NET + VAT;
/// Deposit already received.
pub const PAID: i64 = 200_000;
/// What is still owed.
pub const BALANCE: i64 = TOTAL - PAID;

/// `1234567` → `"12,345.67"`, with a pound sign and a minus when negative.
pub fn money(cents: i64) -> String {
    let sign = if cents < 0 { "-" } else { "" };
    let abs = cents.unsigned_abs();
    let whole = abs / 100;
    let fraction = abs % 100;
    let digits = whole.to_string();
    let mut grouped = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, digit) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(digit);
    }
    format!("{sign}\u{a3}{grouped}.{fraction:02}")
}

fn rect(x0: f64, y0: f64, x1: f64, y1: f64) -> Path {
    let mut p = Path::builder();
    p.rect(Rect::new(x0, y0, x1, y1));
    p.finish()
}

fn fill_rect(b: &mut SceneBuilder<'_>, area: Rect, colour: u32) -> Result<(), Box<dyn Error>> {
    b.fill(
        FillRule::NonZero,
        Affine::IDENTITY,
        &Paint::hex(colour),
        &rect(area.x0, area.y0, area.x1, area.y1),
    )?;
    Ok(())
}

fn rule(
    b: &mut SceneBuilder<'_>,
    from: (f64, f64),
    to: (f64, f64),
    width: f32,
    colour: u32,
) -> Result<(), Box<dyn Error>> {
    let mut line = Path::builder();
    line.move_to(Point::new(from.0, from.1));
    line.line_to(Point::new(to.0, to.1));
    b.stroke(
        &StrokeStyle::new(width),
        Affine::IDENTITY,
        &Paint::hex(colour),
        &line.finish(),
    )?;
    Ok(())
}

/// Draws one line of `text` with `options`. Every run keeps its source text
/// so the invoice stays searchable and copyable.
fn draw(
    b: &mut SceneBuilder<'_>,
    font: &Font,
    text: &str,
    options: &LayoutOptions,
    origin: (f64, f64),
    paint: &Paint,
) -> Result<(), Box<dyn Error>> {
    let shaper = Shaper::new(font, &Variations::new())?;
    let laid = layout(&[shaper], text, options)?;
    if !laid.missing.is_empty() {
        return Err(format!("font does not cover: {:?}", laid.missing).into());
    }
    let at = Affine::translate(Vec2::new(origin.0, origin.1));
    for run in laid.lines.iter().flat_map(|line| &line.runs) {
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
        let source = if run.ellipsis {
            None
        } else {
            Some(SourceText::with_clusters(
                &text[run.range.clone()],
                &clusters,
            ))
        };
        b.draw_glyphs(
            FontRef(0),
            options.shape.size,
            at,
            paint,
            &glyphs,
            GlyphOptions::default(),
            source,
        )?;
    }
    Ok(())
}

fn line(
    b: &mut SceneBuilder<'_>,
    font: &Font,
    text: &str,
    size: f32,
    origin: (f64, f64),
    paint: &Paint,
) -> Result<(), Box<dyn Error>> {
    draw(b, font, text, &LayoutOptions::new(size), origin, paint)
}

#[allow(clippy::too_many_arguments)]
fn right(
    b: &mut SceneBuilder<'_>,
    font: &Font,
    text: &str,
    size: f32,
    left: f64,
    width: f64,
    y: f64,
    paint: &Paint,
) -> Result<(), Box<dyn Error>> {
    draw(
        b,
        font,
        text,
        &LayoutOptions::new(size)
            .width(width as f32)
            .align(Align::Right),
        (left, y),
        paint,
    )
}

#[allow(clippy::too_many_arguments)]
fn centred(
    b: &mut SceneBuilder<'_>,
    font: &Font,
    text: &str,
    size: f32,
    left: f64,
    width: f64,
    y: f64,
    paint: &Paint,
) -> Result<(), Box<dyn Error>> {
    draw(
        b,
        font,
        text,
        &LayoutOptions::new(size)
            .width(width as f32)
            .align(Align::Center),
        (left, y),
        paint,
    )
}

fn draw_invoice(b: &mut SceneBuilder<'_>, font: &Font) -> Result<(), Box<dyn Error>> {
    // Header band.
    fill_rect(b, Rect::new(0.0, 0.0, 210.0, 44.0), NAVY)?;
    let mut mark = Path::builder();
    mark.rounded_rect(Rect::new(18.0, 15.0, 32.0, 29.0), 3.0);
    b.fill(
        FillRule::NonZero,
        Affine::IDENTITY,
        &Paint::hex(ACCENT),
        &mark.finish(),
    )?;
    centred(b, font, "N", 10.0, 18.0, 14.0, 16.0, &Paint::hex(WHITE))?;

    line(
        b,
        font,
        "Northwind Design Co.",
        7.0,
        (38.0, 12.0),
        &Paint::hex(WHITE),
    )?;
    line(
        b,
        font,
        "14 Harbour Lane, Bristol BS1 4QA",
        3.2,
        (38.0, 24.0),
        &Paint::hex(FAINT),
    )?;
    line(
        b,
        font,
        "hello@northwind.studio",
        3.2,
        (38.0, 31.0),
        &Paint::hex(FAINT),
    )?;
    line(
        b,
        font,
        "northwind.studio",
        3.2,
        (38.0, 37.0),
        &Paint::hex(FAINT),
    )?;
    right(
        b,
        font,
        "INVOICE",
        13.0,
        126.0,
        66.0,
        12.0,
        &Paint::hex(WHITE),
    )?;
    right(
        b,
        font,
        INVOICE_NO,
        4.4,
        126.0,
        66.0,
        30.0,
        &Paint::hex(FAINT),
    )?;

    // Billed-to block.
    line(b, font, "BILLED TO", 3.0, (18.0, 53.0), &Paint::hex(GREY))?;
    line(
        b,
        font,
        "Acme Publishing Ltd.",
        4.6,
        (18.0, 60.0),
        &Paint::hex(INK),
    )?;
    for (i, row) in [
        "Attn: Jordan Lee",
        "22 Kingsway",
        "London WC2B 6LE",
        "VAT GB 123 4567 89",
    ]
    .into_iter()
    .enumerate()
    {
        let paint = if i == 3 {
            Paint::hex(GREY)
        } else {
            Paint::hex(INK)
        };
        line(b, font, row, 3.5, (18.0, 67.0 + i as f64 * 6.0), &paint)?;
    }

    // Invoice details, right aligned.
    line(
        b,
        font,
        "INVOICE DETAILS",
        3.0,
        (130.0, 53.0),
        &Paint::hex(GREY),
    )?;
    for (i, (label, value)) in [
        ("Issue date", ISSUE_DATE),
        ("Due date", DUE_DATE),
        ("Terms", "Net 30"),
        ("PO number", "PO-8841"),
    ]
    .into_iter()
    .enumerate()
    {
        let y = 60.0 + i as f64 * 7.0;
        line(b, font, label, 3.3, (130.0, y), &Paint::hex(GREY))?;
        right(b, font, value, 3.3, 150.0, 42.0, y, &Paint::hex(INK))?;
    }

    // Table header.
    fill_rect(b, Rect::new(18.0, 97.0, 192.0, 106.0), NAVY)?;
    for (text, left, width, align) in [
        ("DESCRIPTION", 20.0, 78.0, false),
        ("QTY", 102.0, 18.0, true),
        ("UNIT", 122.0, 24.0, true),
        ("VAT", 148.0, 12.0, true),
        ("AMOUNT", 162.0, 28.0, true),
    ] {
        if align {
            right(b, font, text, 3.0, left, width, 100.0, &Paint::hex(WHITE))?;
        } else {
            line(b, font, text, 3.0, (left, 100.0), &Paint::hex(WHITE))?;
        }
    }

    // Item rows, with a zebra stripe and a rule between them.
    for (i, item) in ITEMS.iter().enumerate() {
        let y = 106.0 + i as f64 * 10.0;
        if i % 2 == 1 {
            fill_rect(b, Rect::new(18.0, y, 192.0, y + 10.0), LIGHT)?;
        }
        line(
            b,
            font,
            item.description,
            3.4,
            (20.0, y + 3.2),
            &Paint::hex(INK),
        )?;
        right(
            b,
            font,
            item.qty,
            3.4,
            102.0,
            18.0,
            y + 3.2,
            &Paint::hex(INK),
        )?;
        right(
            b,
            font,
            &money(item.unit),
            3.4,
            122.0,
            24.0,
            y + 3.2,
            &Paint::hex(INK),
        )?;
        right(
            b,
            font,
            &format!("{}%", item.vat),
            3.4,
            148.0,
            12.0,
            y + 3.2,
            &Paint::hex(GREY),
        )?;
        right(
            b,
            font,
            &money(item.amount),
            3.4,
            162.0,
            28.0,
            y + 3.2,
            &Paint::hex(INK),
        )?;
        rule(b, (20.0, y + 10.0), (190.0, y + 10.0), 0.1, LIGHT)?;
    }

    // Payment details, left of the totals.
    line(
        b,
        font,
        "PAYMENT DETAILS",
        3.0,
        (18.0, 167.0),
        &Paint::hex(GREY),
    )?;
    for (i, row) in [
        "Bank transfer: Northwind Design Co.",
        "Sort code 00-00-00 \u{b7} Account 12345678",
        "IBAN GB00 NWBK 0000 0012 3456 78",
        "Reference: INV-2026-0042",
    ]
    .into_iter()
    .enumerate()
    {
        line(
            b,
            font,
            row,
            3.2,
            (18.0, 174.0 + i as f64 * 6.5),
            &Paint::hex(INK),
        )?;
    }
    line(
        b,
        font,
        "Please quote the invoice number with your payment.",
        3.0,
        (18.0, 201.0),
        &Paint::hex(GREY),
    )?;

    // Totals.
    for (i, (label, value, paint)) in [
        ("Subtotal", money(SUBTOTAL), INK),
        ("Discount (5%)", money(-DISCOUNT), INK),
        ("Net", money(NET), INK),
        ("VAT (20%)", money(VAT), INK),
    ]
    .into_iter()
    .enumerate()
    {
        let y = 167.0 + i as f64 * 7.0;
        line(b, font, label, 3.3, (122.0, y), &Paint::hex(GREY))?;
        right(b, font, &value, 3.3, 145.0, 47.0, y, &Paint::hex(paint))?;
    }

    fill_rect(b, Rect::new(118.0, 196.0, 192.0, 206.0), NAVY)?;
    line(b, font, "TOTAL", 4.2, (122.0, 199.0), &Paint::hex(WHITE))?;
    right(
        b,
        font,
        &money(TOTAL),
        4.2,
        140.0,
        50.0,
        199.0,
        &Paint::hex(WHITE),
    )?;

    line(
        b,
        font,
        "Deposit paid",
        3.3,
        (122.0, 211.0),
        &Paint::hex(GREY),
    )?;
    right(
        b,
        font,
        &money(-PAID),
        3.3,
        145.0,
        47.0,
        211.0,
        &Paint::hex(INK),
    )?;
    line(
        b,
        font,
        "Balance due",
        4.4,
        (122.0, 219.0),
        &Paint::hex(INK),
    )?;
    right(
        b,
        font,
        &money(BALANCE),
        4.6,
        138.0,
        54.0,
        219.0,
        &Paint::hex(ACCENT),
    )?;
    line(
        b,
        font,
        &format!("Payable by {DUE_DATE}"),
        3.0,
        (122.0, 229.0),
        &Paint::hex(GREY),
    )?;

    // Notes and footer.
    line(
        b,
        font,
        "Thank you for your business.",
        4.0,
        (18.0, 240.0),
        &Paint::hex(INK),
    )?;
    line(
        b,
        font,
        "Payment is due within 30 days of the issue date. Late payments may incur a 2% monthly charge.",
        3.0,
        (18.0, 247.0),
        &Paint::hex(GREY),
    )?;
    line(
        b,
        font,
        "Questions? hello@northwind.studio or northwind.studio",
        3.0,
        (18.0, 253.0),
        &Paint::hex(GREY),
    )?;
    rule(b, (18.0, 276.0), (192.0, 276.0), 0.12, LIGHT)?;
    line(
        b,
        font,
        "Northwind Design Co. \u{b7} Registered in England 09876543 \u{b7} VAT GB 123 4567 89",
        2.7,
        (18.0, 282.0),
        &Paint::hex(GREY),
    )?;
    right(
        b,
        font,
        "Page 1 of 1",
        2.7,
        160.0,
        32.0,
        282.0,
        &Paint::hex(GREY),
    )?;

    Ok(())
}

/// Builds the invoice and returns its bytes.
pub fn build() -> Result<Vec<u8>, Box<dyn Error>> {
    let bundled = otf_fonts_bundled::FONTS
        .first()
        .ok_or("otf-fonts-bundled ships no fonts")?;
    let font = Font::from_bytes(bundled.data.into(), 0)?;

    let mut scene = Scene::with_unit(SceneUnit::Millimeter);
    let mut b = SceneBuilder::new(&mut scene);
    // Record the font under the handle the writer gets it as (2D-Engine D-97).
    b.add_font(
        FontRef(0),
        FontIdentity::new(font.fingerprint(), font.index()),
    )?;
    draw_invoice(&mut b, &font)?;
    b.finish()?;

    let mut writer = PdfWriter::new();
    writer.add_font(FontRef(0), font);
    writer.add_scene(&scene, PAGE)?;
    writer.add_link(
        0,
        Rect::new(38.0, 29.5, 110.0, 34.0),
        Target::uri("mailto:hello@northwind.studio"),
    )?;
    writer.add_link(
        0,
        Rect::new(38.0, 35.5, 110.0, 40.0),
        Target::uri("https://northwind.studio"),
    )?;
    writer.set_bookmarks(vec![Bookmark::new(
        format!("Invoice {INVOICE_NO}"),
        Target::page(0),
    )]);

    let mut doc = writer.finish()?;
    doc.set_info(&Info {
        title: Some(format!("Invoice {INVOICE_NO}")),
        author: Some("Northwind Design Co.".to_string()),
        subject: Some("Invoice for Acme Publishing Ltd.".to_string()),
        creator: Some("otf-pdf example".to_string()),
        ..Info::default()
    })?;
    Ok(doc.save(&SaveOptions::default())?)
}

fn main() -> Result<(), Box<dyn Error>> {
    let out = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "invoice.pdf".to_string());
    let bytes = build()?;
    std::fs::write(&out, &bytes)?;
    println!("wrote {out} ({} bytes)", bytes.len());
    Ok(())
}
