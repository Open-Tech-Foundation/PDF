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
    let half = content.len() / 2;
    let (map, drawn) = content.split_at(half);
    let mut out = b"%PDF-1.7\n1 0 obj\n<</Type/Catalog/Pages 2 0 R>>\nendobj\n\
        2 0 obj\n<</Type/Pages/Kids[3 0 R]/Count 1>>\nendobj\n\
        3 0 obj\n<</Type/Page/Parent 2 0 R/MediaBox[0 0 612 792]\
        /Resources<</Font<</F1 5 0 R>>>>/Contents 4 0 R>>\nendobj\n\
        5 0 obj\n<</Type/Font/Subtype/Type1/BaseFont/Helvetica/ToUnicode 6 0 R>>\nendobj\n"
        .to_vec();
    for (id, before, body, after) in [
        (
            4,
            &b"BT /F1 24 Tf 72 720 Td (Hello) Tj "[..],
            drawn,
            &b" ET"[..],
        ),
        (6, b"1 beginbfchar <41> <0B95> endbfchar ", map, b""),
    ] {
        let length = before.len() + body.len() + after.len();
        out.extend(format!("{id} 0 obj\n<</Length {length}>>\nstream\n").bytes());
        out.extend([before, body, after].concat());
        out.extend(b"\nendstream\nendobj\n");
    }
    out.extend(b"trailer\n<</Size 7/Root 1 0 R>>\n%%EOF\n");
    out
}
