//! Telling letter spacing from kerning (D66), for runs whose scene does not
//! say: it has where each glyph is, and not why.

use otf_2d_engine_scene::Glyph;
use otf_fonts_core::Tag;
use otf_fonts_shape::{Feature, ShapeOptions};

use crate::fonts::FontEntry;
use crate::page::NO_GAP;

/// The ligatures that are off in letter-spaced text (CSS Text 3, and
/// `otf-fonts`).
const LIGATURES: [&[u8; 4]; 4] = [b"liga", b"clig", b"dlig", b"hlig"];

/// Whether a left-to-right run of `text` has letter spacing: every cluster
/// that another follows in the same word has the same extra advance, not
/// zero, beyond what shaping the text in the run's font gives it. That holds
/// the kerning, so kerned text has none, and it does not matter which pairs
/// of letter-spaced text are kerned.
///
/// The same is to [`NO_GAP`] of the font size, under which positions are
/// rounding. Between words, justification and word spacing add space too, so
/// that is not looked at. A run the font does not shape to the same glyphs
/// (it was set with other features) has none that can be told.
pub(crate) fn is_letter_spaced(
    font: &FontEntry,
    glyphs: &[Glyph],
    text: &str,
    clusters: &[u32],
    size: f64,
) -> bool {
    let none = NO_GAP * size;
    // Pairs of glyphs next to each other in a word, by the first's index.
    let is_space = |cluster: u32| {
        let rest = text.get(cluster as usize..).unwrap_or_default();
        rest.chars().next().is_none_or(char::is_whitespace)
    };
    let inside: Vec<usize> = clusters
        .windows(2)
        .enumerate()
        .filter(|(_, pair)| !pair.iter().any(|c| is_space(*c)))
        .map(|(i, _)| i)
        .collect();
    let x = |i: usize| glyphs.get(i).map_or(0.0, |g| f64::from(g.x));
    // Most text: each glyph where the last one's advance ends.
    let advance = |i: usize| {
        let id = glyphs.get(i).and_then(|g| u16::try_from(g.id).ok());
        id.map_or(0.0, |id| font.advance(id) * size / font.units_per_em())
    };
    if inside
        .iter()
        .all(|&i| (x(i + 1) - x(i) - advance(i)).abs() <= none)
    {
        return false;
    }
    let Some(shaper) = font.shaper() else {
        return false;
    };
    let off = |tags: &[&[u8; 4]]| -> Vec<Feature> {
        tags.iter().map(|t| Feature::new(Tag::new(t), 0)).collect()
    };
    // As letter-spaced text is shaped, then with its ligatures, then without
    // kerning. The first that explains the run decides: a plain kerned run
    // is one with no spacing, before it could be one with no kerning.
    let mut unkerned = off(&LIGATURES);
    unkerned.extend(off(&[b"kern"]));
    for features in [off(&LIGATURES), Vec::new(), unkerned] {
        let mut options = ShapeOptions::new(size as f32);
        options.features = features;
        let Ok(shaped) = shaper.shape(text, &options) else {
            return false;
        };
        let same = shaped.len() == glyphs.len()
            && shaped
                .iter()
                .zip(glyphs.iter().zip(clusters))
                .all(|(s, (g, c))| s.id.0 == g.id && s.cluster == *c);
        if !same {
            continue;
        }
        // How far each glyph is from where shaping alone puts it.
        let mut pen = 0.0;
        let mut moved = Vec::with_capacity(glyphs.len());
        for (i, s) in shaped.iter().enumerate() {
            moved.push(x(i) - pen - f64::from(s.x_offset));
            pen += f64::from(s.x_advance);
        }
        let (mut least, mut most) = (f64::INFINITY, f64::NEG_INFINITY);
        let mut whole = true;
        for &i in &inside {
            let step = match moved.get(i..i + 2) {
                Some([a, b]) => b - a,
                _ => 0.0,
            };
            if clusters.get(i) == clusters.get(i + 1) {
                // A cluster is spaced as one.
                whole &= step.abs() <= none;
            } else {
                least = least.min(step);
                most = most.max(step);
            }
        }
        if whole && most - least <= none {
            return least > none || most < -none;
        }
    }
    false
}
