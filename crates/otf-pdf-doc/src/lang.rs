//! Language tags: the shape check behind the catalog's `/Lang` (§14.9.2.1).
//!
//! PDF takes a BCP 47 tag (RFC 5646). This checks that a tag is
//! *well-formed* by RFC 5646 §2.1's grammar; it does not look subtags up in
//! the IANA registry, so `qq-Zzzz` and even `english-language` pass, and
//! `en_US` does not.

/// The irregular grandfathered tags (RFC 5646 §2.2.8), which the grammar
/// alone would refuse. The regular ones (`art-lojban`, `zh-min-nan`, …)
/// already fit it.
const IRREGULAR: [&str; 17] = [
    "en-gb-oed",
    "i-ami",
    "i-bnn",
    "i-default",
    "i-enochian",
    "i-hak",
    "i-klingon",
    "i-lux",
    "i-mingo",
    "i-navajo",
    "i-pwn",
    "i-tao",
    "i-tay",
    "i-tsu",
    "sgn-be-fr",
    "sgn-be-nl",
    "sgn-ch-de",
];

fn alpha(s: &str, len: std::ops::RangeInclusive<usize>) -> bool {
    len.contains(&s.len()) && s.bytes().all(|b| b.is_ascii_alphabetic())
}

fn alphanum(s: &str, len: std::ops::RangeInclusive<usize>) -> bool {
    len.contains(&s.len()) && s.bytes().all(|b| b.is_ascii_alphanumeric())
}

fn digits(s: &str, len: usize) -> bool {
    s.len() == len && s.bytes().all(|b| b.is_ascii_digit())
}

/// Whether `tag` is a well-formed BCP 47 language tag (RFC 5646), such as
/// `en-GB` or `ta`, case ignored. Subtags are not looked up in the registry.
pub fn is_well_formed(tag: &str) -> bool {
    if !tag.is_ascii() {
        return false;
    }
    let lower = tag.to_ascii_lowercase();
    if IRREGULAR.contains(&lower.as_str()) {
        return true;
    }
    let parts: Vec<&str> = lower.split('-').collect();
    let mut rest = parts.as_slice();
    // A tag that is all private use: `x-whatever`.
    if let Some((&"x", tail)) = rest.split_first() {
        return private_use(tail);
    }

    // language = 2*3ALPHA ["-" extlang] / 4ALPHA / 5*8ALPHA
    let Some((&language, tail)) = rest.split_first() else {
        return false;
    };
    if !alpha(language, 2..=8) {
        return false;
    }
    rest = tail;
    // extlang = 3ALPHA *2("-" 3ALPHA), only after a two- or three-letter
    // language.
    if language.len() <= 3 {
        let mut ext = 0;
        while let Some((&sub, tail)) = rest.split_first() {
            if ext == 3 || !alpha(sub, 3..=3) {
                break;
            }
            ext += 1;
            rest = tail;
        }
    }
    // script = 4ALPHA
    if let Some((&sub, tail)) = rest.split_first()
        && alpha(sub, 4..=4)
    {
        rest = tail;
    }
    // region = 2ALPHA / 3DIGIT
    if let Some((&sub, tail)) = rest.split_first()
        && (alpha(sub, 2..=2) || digits(sub, 3))
    {
        rest = tail;
    }
    // variant = 5*8alphanum / (DIGIT 3alphanum)
    while let Some((&sub, tail)) = rest.split_first() {
        let digit_led = sub.len() == 4
            && sub.as_bytes().first().is_some_and(u8::is_ascii_digit)
            && alphanum(sub, 4..=4);
        if !(alphanum(sub, 5..=8) || digit_led) {
            break;
        }
        rest = tail;
    }
    // extension = singleton 1*("-" (2*8alphanum)); singleton is any
    // alphanumeric but `x`.
    while let Some((&sub, tail)) = rest.split_first() {
        if sub.len() != 1 || sub == "x" || !alphanum(sub, 1..=1) {
            break;
        }
        let taken = tail.iter().take_while(|s| alphanum(s, 2..=8)).count();
        if taken == 0 {
            return false;
        }
        rest = tail.get(taken..).unwrap_or_default();
    }
    // privateuse = "x" 1*("-" (1*8alphanum))
    match rest.split_first() {
        None => true,
        Some((&"x", tail)) => private_use(tail),
        Some(_) => false,
    }
}

/// `1*("-" (1*8alphanum))`, the part after an `x`.
fn private_use(subtags: &[&str]) -> bool {
    !subtags.is_empty() && subtags.iter().all(|s| alphanum(s, 1..=8))
}

#[cfg(test)]
mod tests {
    use super::is_well_formed;

    #[test]
    fn accepts_well_formed_tags() {
        for tag in [
            "en",
            "EN-us",
            "de-CH-1996",
            "ta-IN",
            "zh-Hant-TW",
            "sr-Latn-RS",
            "es-419",
            "zh-yue-HK",
            "zh-min-nan",
            "sl-rozaj-biske",
            "de-CH-x-phonebk",
            "en-a-bbb-x-a-ccc",
            "x-whatever",
            "qaa-Qaaa-QM-x-southern",
            "i-klingon",
            "en-GB-oed",
            "art-lojban",
            "abcdefgh",
            "hy-Latn-IT-arevela",
            "de-1901",
        ] {
            assert!(is_well_formed(tag), "{tag}");
        }
    }

    #[test]
    fn refuses_malformed_tags() {
        for tag in [
            "",
            "-",
            "e",
            "en-",
            "-en",
            "en--US",
            "en_US",
            "en US",
            "englishlanguage",
            "abcdefghi",
            "123",
            "en-a",
            "en-a-x",
            "en-x",
            "en-x-abcdefghi",
            "x",
            "de-419-DE",
            "en-US-a",
            "fr-ça",
            "en-12345678901",
            "abcd-ext-ext",
        ] {
            assert!(!is_well_formed(tag), "{tag:?}");
        }
    }
}
