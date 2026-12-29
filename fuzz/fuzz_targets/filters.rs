//! Decode arbitrary bytes through every filter, with and without a PNG
//! predictor. The property is that nothing panics and the output limit holds.
//!
//! An input reaches the target if something decodes from it. Half of those for
//! Flate are compressed first and then have a byte changed, as arbitrary bytes
//! are hardly ever a stream.
#![no_main]

use libfuzzer_sys::fuzz_target;
use otf_pdf_fuzz::record;
use otf_pdf_syntax::filters::{Filter, decode, flate_encode};
use otf_pdf_syntax::{Dict, Limits, Name, Strictness};

const LIMIT: u64 = 1 << 22;

fuzz_target!(|data: &[u8]| {
    let Some((&selector, input)) = data.split_first() else {
        return record(false);
    };
    let names = [
        "FlateDecode",
        "LZWDecode",
        "ASCII85Decode",
        "ASCIIHexDecode",
        "RunLengthDecode",
    ];
    let name = names[usize::from(selector) % names.len()];
    let params = (selector & 0x80 != 0).then(|| {
        let mut p = Dict::new();
        p.insert("Predictor", i64::from(10 + (selector >> 4 & 0x7) % 6));
        p.insert("Columns", i64::from(selector & 0xf) + 1);
        p.insert("Colors", i64::from(selector >> 5 & 0x3) + 1);
        p
    });
    let made = match input {
        [kind, at, change, plain @ ..] if name == "FlateDecode" && kind % 2 == 0 => {
            let mut made = flate_encode(plain).expect("anything compresses");
            let at = usize::from(*at) * made.len() / 256;
            made[at] ^= change;
            Some(made)
        }
        _ => None,
    };
    let input = made.as_deref().unwrap_or(input);
    let limits = Limits {
        max_decoded_size: LIMIT,
        ..Limits::default()
    };
    let filters = [Filter {
        name: Name::from(name),
        params,
    }];
    let mut decoded = false;
    for mode in [Strictness::Lenient, Strictness::Strict] {
        if let Ok(out) = decode(input, &filters, &limits, mode, None) {
            assert!(out.data.len() as u64 <= LIMIT, "output bound exceeded");
            decoded |= !out.data.is_empty();
        }
    }
    record(decoded);
});
