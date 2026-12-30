//! Tokenize arbitrary bytes as a content stream and parse them as a CMap.
//! The property is that nothing panics.
//!
//! An input reaches the target if it holds an operator with an operand, or a
//! CMap that maps something. Half of them are given a few words of either
//! language, as arbitrary bytes seldom spell one.
#![no_main]

use libfuzzer_sys::fuzz_target;
use otf_pdf_content::parse_content;
use otf_pdf_font::CMap;
use otf_pdf_fuzz::record;
use otf_pdf_syntax::Limits;

fuzz_target!(|data: &[u8]| {
    const WORDS: [&str; 16] = [
        "BT",
        "ET",
        "/F1 12 Tf",
        "(a\\(b) Tj",
        "[(a) -20 <0b>] TJ",
        "1 0 0 1 5 5 cm",
        "q",
        "Q",
        "/P <</MCID 0>> BDC",
        "EMC",
        "BI /W 1 /H 1 /BPC 8 /CS /G ID x EI",
        "1 begincodespacerange <00> <ff> endcodespacerange",
        "1 beginbfchar <41> <0B95> endbfchar",
        "1 beginbfrange <42> <50> <0B96> endbfrange",
        "1 begincidrange <00> <ff> 7 endcidrange",
        "1 beginbfrange <01> <02> [<0041> <0042>] endbfrange",
    ];
    let spelt = data
        .split_first()
        .filter(|(k, _)| **k % 2 == 1)
        .map(|(_, rest)| {
            let mut out = Vec::new();
            for piece in rest.chunks(6) {
                let (word, raw) = piece.split_at(1);
                out.extend(WORDS[usize::from(word[0]) % WORDS.len()].bytes());
                out.push(b' ');
                // Whatever follows a word may break it, or the next.
                if word[0] >= 128 {
                    out.extend(raw);
                }
                out.push(b' ');
            }
            out
        });
    let data = spelt.as_deref().unwrap_or(data);
    let parsed = parse_content(data, &Limits::default());
    // One over a limit maps nothing.
    let cmap = CMap::parse(data, &Limits::default()).unwrap_or_default();
    let mut reached = parsed.is_ok_and(|ops| ops.iter().any(|op| !op.operands.is_empty()));
    for (code, _) in cmap.codes(data).into_iter().take(256) {
        reached |= cmap.unicode(code).is_some();
        let _ = cmap.cid(code);
    }
    record(reached);
});
