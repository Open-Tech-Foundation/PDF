//! What the fuzz targets share: the count of inputs that got as far as what
//! a target tests, and files to damage, as arbitrary bytes are hardly ever a
//! PDF.

use std::sync::Mutex;
use std::time::{Duration, Instant};

struct Tally {
    inputs: u64,
    reached: u64,
    printed: Option<Instant>,
}

static TALLY: Mutex<Tally> = Mutex::new(Tally {
    inputs: 0,
    reached: 0,
    printed: None,
});

/// Counts an input, and whether it reached what the target tests. The totals
/// go to stderr about once a second, as libFuzzer ends the process without a
/// chance to do it last. `scripts/fuzz.sh` fails a target under a fifth.
pub fn record(reached: bool) {
    let mut tally = TALLY.lock().unwrap();
    tally.inputs += 1;
    tally.reached += u64::from(reached);
    if tally
        .printed
        .is_none_or(|at| at.elapsed() >= Duration::from_secs(1))
    {
        tally.printed = Some(Instant::now());
        eprintln!(
            "reach: {} of {} inputs, {}%",
            tally.reached,
            tally.inputs,
            tally.reached * 100 / tally.inputs
        );
    }
}

/// Files of each structure a reader meets: classic and stream
/// cross-references, object streams, tags, encryption, embedded fonts.
const FILES: [&[u8]; 6] = [
    include_bytes!("../../corpus/malformed/minimal-valid.pdf"),
    include_bytes!("../../corpus/malformed/missing-xref.pdf"),
    include_bytes!("../../corpus/encrypted/r6-aes-256-empty-user.pdf"),
    include_bytes!("../../corpus/encrypted/r3-rc4-128-empty-user.pdf"),
    include_bytes!("../../corpus/text/tamil-chromium.pdf"),
    include_bytes!("../../docs/assets/pdfs/invoice.pdf"),
];

/// The PDF an input stands for: itself if it has a header, or if its first
/// byte says so; a page whose content it is; or one of [`FILES`] with up to
/// four bytes changed. Damage to a valid file gets deeper than arbitrary
/// bytes, which end at the header.
pub fn pdf(data: &[u8]) -> Vec<u8> {
    let headed = data.windows(5).take(2048).any(|w| w == b"%PDF-");
    match data {
        [kind, rest @ ..] if !headed && kind % 8 == 1 => page(rest),
        [kind, file, count, edits @ ..] if !headed && kind % 8 > 1 => {
            let mut out = FILES[usize::from(*file) % FILES.len()].to_vec();
            for edit in edits.chunks_exact(3).take(usize::from(count % 4) + 1) {
                let place = usize::from(u16::from_le_bytes([edit[0], edit[1]]));
                let at = place * out.len() / 65_536;
                out[at] ^= edit[2].max(1);
            }
            out
        }
        _ => data.to_vec(),
    }
}

/// A one-page file with `content` between text operators, in a font whose
/// `ToUnicode` is the same bytes, so that both parsers see them.
pub fn page(content: &[u8]) -> Vec<u8> {
    let (map, drawn) = content.split_at(content.len() / 2);
    one_page(
        "/Subtype/Type1/BaseFont/Helvetica/ToUnicode 6 0 R",
        &[b"BT /F1 24 Tf 72 720 Td (Hello) Tj ", drawn, b" ET"],
        &[b"1 beginbfchar <41> <0B95> endbfchar ", map],
    )
}

/// A one-page file that shows a string in a composite font. The first half
/// of `data` is more of its CMap, which is its encoding, `ToUnicode` and,
/// read as an array, its widths; the second is the string.
pub fn composite(data: &[u8]) -> Vec<u8> {
    let (map, shown) = data.split_at(data.len() / 2);
    let shown: String = shown.iter().map(|b| format!("{b:02x}")).collect();
    // As many numbers as there are bytes, up to what an object may hold.
    let widths: String = map.iter().take(4096).map(|b| format!("{b} ")).collect();
    let font = format!(
        "/Subtype/Type0/BaseFont/A/Encoding 6 0 R/ToUnicode 6 0 R\
         /DescendantFonts[<</Subtype/CIDFontType2/BaseFont/A/W[{widths}]/W2[{widths}]>>]"
    );
    one_page(
        &font,
        &[
            b"BT /F1 24 Tf 72 720 Td <4142> Tj <",
            shown.as_bytes(),
            b"> Tj ET",
        ],
        &[
            b"1 begincodespacerange <41> <42> endcodespacerange \
              1 beginbfrange <41> <42> <0B95> endbfrange \
              1 begincidrange <41> <42> 1 endcidrange ",
            map,
        ],
    )
}

/// A one-page file: the entries of its font (object 5), its content, and a
/// CMap (object 6).
fn one_page(font: &str, content: &[&[u8]], map: &[&[u8]]) -> Vec<u8> {
    let stream = |parts: &[&[u8]]| {
        let body = parts.concat();
        let head = format!("<</Length {}>>\nstream\n", body.len());
        [head.as_bytes(), &body, b"\nendstream"].concat()
    };
    let objects = [
        b"<</Type/Catalog/Pages 2 0 R>>".to_vec(),
        b"<</Type/Pages/Kids[3 0 R]/Count 1>>".to_vec(),
        b"<</Type/Page/Parent 2 0 R/MediaBox[0 0 612 792]\
          /Resources<</Font<</F1 5 0 R>>>>/Contents 4 0 R>>"
            .to_vec(),
        stream(content),
        format!("<</Type/Font{font}>>").into_bytes(),
        stream(map),
    ];
    let mut out = b"%PDF-1.7\n".to_vec();
    // With a cross-reference table, as an input may hold objects of its own,
    // which a search for them would find.
    let mut xref = "xref\n0 7\n0000000000 65535 f \n".to_owned();
    for (i, object) in objects.iter().enumerate() {
        xref += &format!("{:010} 00000 n \n", out.len());
        out.extend(format!("{} 0 obj\n", i + 1).bytes());
        out.extend(object);
        out.extend(b"\nendobj\n");
    }
    let at = out.len();
    out.extend(xref.bytes());
    out.extend(format!("trailer\n<</Size 7/Root 1 0 R>>\nstartxref\n{at}\n%%EOF\n").bytes());
    out
}
