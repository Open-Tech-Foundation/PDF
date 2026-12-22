//! An ICC profile for sRGB, for PDF/A's output intent (DECISIONS.md D55).
//!
//! Built here from the published numbers of IEC 61966-2-1 and Bradford
//! adaptation to D50, as ICC.1:2004-10 (4.2, the version PDF 1.7 names)
//! lays out a matrix profile, so it carries no one else's licence.

/// Red, green and blue primaries, as XYZ under D50.
const PRIMARIES: [(&[u8; 4], [f64; 3]); 3] = [
    (b"rXYZ", [0.436_065_67, 0.222_488_4, 0.013_916_02]),
    (b"gXYZ", [0.385_147_09, 0.716_873_17, 0.097_076_42]),
    (b"bXYZ", [0.143_066_41, 0.060_607_91, 0.714_096_07]),
];

/// D50, the white all profiles are relative to.
const D50: [f64; 3] = [0.964_202_88, 1.0, 0.824_905_4];

/// Bradford adaptation from sRGB's white, D65, to D50.
const ADAPTATION: [f64; 9] = [
    1.047_882_08,
    0.022_918_7,
    -0.050_216_68,
    0.029_586_79,
    0.990_478_52,
    -0.017_074_58,
    -0.009_246_83,
    0.015_075_68,
    0.751_678_47,
];

/// The sRGB curve: exponent 2.4, `a`, `b`, `c` and `d` of
/// `(a·x + b)^2.4` from `d` up and `c·x` below.
const CURVE: [f64; 5] = [2.4, 1.0 / 1.055, 0.055 / 1.055, 1.0 / 12.92, 0.040_45];

fn fixed(values: &[f64]) -> impl Iterator<Item = u8> + '_ {
    values
        .iter()
        .flat_map(|v| ((v * 65536.0).round() as i32).to_be_bytes())
}

/// A tag's type signature and its reserved word.
fn typed(kind: &[u8; 4]) -> Vec<u8> {
    let mut out = kind.to_vec();
    out.extend([0; 4]);
    out
}

fn text(s: &str) -> Vec<u8> {
    let utf16: Vec<u8> = s.encode_utf16().flat_map(u16::to_be_bytes).collect();
    let mut out = typed(b"mluc");
    // One record of 12 bytes: language, country, length, offset.
    for n in [1u32, 12] {
        out.extend(n.to_be_bytes());
    }
    out.extend(b"enUS");
    for n in [utf16.len() as u32, 28] {
        out.extend(n.to_be_bytes());
    }
    out.extend(utf16);
    out
}

fn numbers(kind: &[u8; 4], values: &[f64]) -> Vec<u8> {
    let mut out = typed(kind);
    out.extend(fixed(values));
    out
}

/// The profile's bytes.
pub(crate) fn srgb() -> Vec<u8> {
    let mut curve = typed(b"para");
    curve.extend([0, 3, 0, 0]);
    curve.extend(fixed(&CURVE));
    let mut tags: Vec<(&[u8; 4], Vec<u8>)> = vec![
        (b"desc", text("sRGB IEC61966-2.1 (otf-pdf)")),
        (b"cprt", text("No copyright, use freely")),
        (b"wtpt", numbers(b"XYZ ", &D50)),
        (b"chad", numbers(b"sf32", &ADAPTATION)),
    ];
    for (tag, xyz) in PRIMARIES {
        tags.push((tag, numbers(b"XYZ ", &xyz)));
    }
    tags.push((b"rTRC", curve));

    // The three curves share their data.
    let count = tags.len() + 2;
    let mut table = (count as u32).to_be_bytes().to_vec();
    let mut data = Vec::new();
    let start = 128 + 4 + 12 * count;
    let mut last = [0u8; 8];
    for (tag, bytes) in &tags {
        let mut place = [0u8; 8];
        place[..4].copy_from_slice(&((start + data.len()) as u32).to_be_bytes());
        place[4..].copy_from_slice(&(bytes.len() as u32).to_be_bytes());
        table.extend(*tag);
        table.extend(place);
        last = place;
        data.extend(bytes);
        data.resize(data.len().next_multiple_of(4), 0);
    }
    for tag in [b"gTRC", b"bTRC"] {
        table.extend(tag);
        table.extend(last);
    }

    let mut out = Vec::with_capacity(start + data.len());
    out.extend(((start + data.len()) as u32).to_be_bytes());
    out.extend([0; 4]); // no preferred engine
    out.extend([4, 0x20, 0, 0]);
    out.extend(b"mntrRGB XYZ ");
    // A fixed date, so the bytes are always the same.
    for n in [2026u16, 1, 1, 0, 0, 0] {
        out.extend(n.to_be_bytes());
    }
    out.extend(b"acsp");
    // Platform, flags, device and attributes, perceptual intent: all zero.
    out.resize(68, 0);
    out.extend(fixed(&D50));
    out.resize(128, 0);
    out.extend(table);
    out.extend(data);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn primaries_add_up_to_white() {
        for (i, white) in D50.iter().enumerate() {
            let sum: f64 = PRIMARIES.iter().map(|(_, xyz)| xyz[i]).sum();
            assert!((sum - white).abs() < 2e-4, "{sum} {white}");
        }
    }

    #[test]
    fn the_curve_is_the_scenes() {
        let [g, a, b, c, d] = CURVE;
        for i in 0..=100 {
            let x = f64::from(i) / 100.0;
            let linear = if x >= d { (a * x + b).powf(g) } else { c * x };
            let back = f64::from(otf_2d_engine_color::linear_to_srgb(linear as f32));
            assert!((back - x).abs() < 1e-4, "{x} {back}");
        }
    }

    #[test]
    fn the_profile_is_well_formed() {
        let p = srgb();
        let word = |at: usize| u32::from_be_bytes(p[at..at + 4].try_into().unwrap()) as usize;
        assert_eq!(word(0), p.len());
        assert_eq!(&p[36..40], b"acsp");
        assert_eq!(word(128), 10);
        for i in 0..10 {
            let entry = 132 + 12 * i;
            let (offset, size) = (word(entry + 4), word(entry + 8));
            assert!(offset % 4 == 0 && offset + size <= p.len());
            assert_eq!(&p[offset + 4..offset + 8], [0; 4]);
        }
        assert!(p.len() < 700, "{}", p.len());
        assert_eq!(p, srgb());
    }
}
