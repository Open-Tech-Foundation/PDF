//! Find the header in arbitrary bytes. The property is that nothing panics and
//! a found header lies inside the search window and the input.
//!
//! An input reaches the target if a header is found. Half of them are given
//! one, behind as much of the input as the first bytes say.
#![no_main]

use libfuzzer_sys::fuzz_target;
use otf_pdf_fuzz::record;
use otf_pdf_syntax::{HEADER_SEARCH_WINDOW, find_header};

fuzz_target!(|data: &[u8]| {
    let given = match data {
        [kind, junk, version, rest @ ..] if kind % 2 == 1 => {
            let (before, after) = rest.split_at(usize::from(*junk) * 5 % (rest.len() + 1));
            let digits = [b'1' + version % 3, b'.', b'0' + version / 3 % 10];
            Some([before, b"%PDF-", &digits, after].concat())
        }
        _ => None,
    };
    let data = given.as_deref().unwrap_or(data);
    let found = find_header(data);
    record(found.is_ok());
    if let Ok(header) = found {
        assert!(header.offset < HEADER_SEARCH_WINDOW);
        assert!(header.offset < data.len() as u64);
        let at = &data[header.offset as usize..];
        assert!(at.starts_with(b"%PDF-"));
    }
});
