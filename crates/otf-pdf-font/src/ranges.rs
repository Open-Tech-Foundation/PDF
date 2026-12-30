//! Lookup in a font's tables: ranges of codes or CIDs that a file gives in
//! any order and overlapping, and a CMap's code space. Both are arranged
//! once, so that finding a code does not read the table again (D65).

use std::collections::{BinaryHeap, HashSet};

use otf_pdf_syntax::{Error, LimitKind, Limits, Result};

/// Values for ranges of numbers. Where ranges overlap, the last given wins.
#[derive(Debug, Clone)]
pub(crate) struct Ranges<T> {
    /// (first, last, value) as given.
    given: Vec<(u32, u32, T)>,
    /// (first, last, index of the range that wins): in order, not
    /// overlapping, and at most twice as many as given.
    pieces: Vec<(u32, u32, usize)>,
}

impl<T> Default for Ranges<T> {
    fn default() -> Self {
        Self {
            given: Vec::new(),
            pieces: Vec::new(),
        }
    }
}

impl<T> Ranges<T> {
    pub fn new(given: Vec<(u32, u32, T)>) -> Self {
        let mut order: Vec<(u32, usize)> = given
            .iter()
            .enumerate()
            .filter(|(_, (first, last, _))| first <= last)
            .map(|(i, (first, _, _))| (*first, i))
            .collect();
        order.sort_unstable();
        let mut order = order.into_iter().peekable();
        let mut pieces: Vec<(u32, u32, usize)> = Vec::with_capacity(order.len());
        // The ranges begun and perhaps not ended: the last given on top.
        let mut open: BinaryHeap<(usize, u32)> = BinaryHeap::new();
        // 64 bits, for the number after the last.
        let mut at = 0u64;
        loop {
            while open.peek().is_some_and(|(_, last)| u64::from(*last) < at) {
                open.pop();
            }
            if open.is_empty() {
                match order.peek() {
                    Some((first, _)) => at = at.max(u64::from(*first)),
                    None => break,
                }
            }
            while let Some((_, i)) = order.next_if(|(first, _)| u64::from(*first) <= at) {
                if let Some((_, last, _)) = given.get(i) {
                    open.push((i, *last));
                }
            }
            let Some((winner, last)) = open.peek().copied() else {
                continue;
            };
            // It holds until it ends, or another begins.
            let end = match order.peek() {
                Some((next, _)) if *next <= last => next - 1,
                _ => last,
            };
            // Always so: `at` is at most `last`.
            if let Ok(first) = u32::try_from(at) {
                match pieces.last_mut() {
                    // A range that began and lost does not cut the winner.
                    Some(p) if p.2 == winner && u64::from(p.1) + 1 == at => p.1 = end,
                    _ => pieces.push((first, end, winner)),
                }
            }
            at = u64::from(end) + 1;
        }
        Self { given, pieces }
    }

    /// The first number and the value of the range `n` is in.
    pub fn get(&self, n: u32) -> Option<(u32, &T)> {
        let i = self.pieces.partition_point(|(first, _, _)| *first <= n);
        let (_, last, winner) = self.pieces.get(i.checked_sub(1)?)?;
        if n > *last {
            return None;
        }
        self.given
            .get(*winner)
            .map(|(first, _, value)| (*first, value))
    }

    pub fn is_empty(&self) -> bool {
        self.given.is_empty()
    }
}

/// The codes of one length in a code space.
#[derive(Debug, Clone, Default)]
struct Codes {
    /// Ranges that are one run of numbers: in order, and merged.
    runs: Vec<(u32, u32)>,
    /// The others, where each byte has bounds of its own (`<8140> <9FFC>`).
    /// For each place in a code and each byte there, one bit for each range
    /// that takes it: `width` words.
    bytes: Vec<u64>,
    width: usize,
}

/// A CMap's code space (§9.7.6.2): which bytes make a code.
#[derive(Debug, Clone, Default)]
pub(crate) struct CodeSpace {
    /// By length, 1 to 4.
    lengths: [Codes; 4],
    /// The shortest code there is, or 0 without any.
    shortest: usize,
}

impl CodeSpace {
    /// `ranges` are bounds of one length, 1 to 4, each byte within its own.
    pub fn new(ranges: &[(Vec<u8>, Vec<u8>)], limits: &Limits) -> Result<Self> {
        let mut out = Self {
            shortest: ranges.iter().map(|(low, _)| low.len()).min().unwrap_or(0),
            ..Self::default()
        };
        let most = usize::try_from(limits.max_code_space_blocks).unwrap_or(usize::MAX);
        let mut blocks = 0;
        for (codes, length) in out.lengths.iter_mut().zip(1..) {
            let mut runs = Vec::new();
            let mut apart = HashSet::new();
            for (low, high) in ranges.iter().filter(|(low, _)| low.len() == length) {
                if low.iter().zip(high).any(|(l, h)| l > h) {
                    continue; // Nothing is in it.
                }
                // A run: equal bytes, then one that varies, then all of the
                // rest.
                let mut rest = low.iter().zip(high).skip_while(|(l, h)| l == h).skip(1);
                if rest.all(|(l, h)| (*l, *h) == (0, 0xff)) {
                    runs.push((number(low), number(high)));
                } else if apart.insert((low.as_slice(), high.as_slice())) {
                    blocks += 1;
                    if blocks > most {
                        return Err(Error::Limit(LimitKind::CodeSpaceBlocks));
                    }
                }
            }
            runs.sort_unstable();
            for (low, high) in runs {
                match codes.runs.last_mut() {
                    Some((_, end)) if low <= end.saturating_add(1) => *end = high.max(*end),
                    _ => codes.runs.push((low, high)),
                }
            }
            codes.width = apart.len().div_ceil(64);
            codes.bytes = vec![0; length * 256 * codes.width];
            for (i, (low, high)) in apart.into_iter().enumerate() {
                for (place, (l, h)) in low.iter().zip(high).enumerate() {
                    for byte in *l..=*h {
                        let at = (place * 256 + usize::from(byte)) * codes.width + i / 64;
                        if let Some(word) = codes.bytes.get_mut(at) {
                            *word |= 1 << (i % 64);
                        }
                    }
                }
            }
        }
        Ok(out)
    }

    pub fn is_empty(&self) -> bool {
        self.shortest == 0
    }

    /// The length of the code `bytes` begins with; if they begin none, of
    /// the shortest there is, or what is left.
    pub fn next(&self, bytes: &[u8]) -> usize {
        (1..=4)
            .zip(&self.lengths)
            .find(|(length, codes)| bytes.get(..*length).is_some_and(|code| codes.has(code)))
            .map_or_else(
                || self.shortest.max(1).min(bytes.len()).max(1),
                |(length, _)| length,
            )
    }
}

impl Codes {
    fn has(&self, code: &[u8]) -> bool {
        let n = number(code);
        let i = self.runs.partition_point(|(low, _)| *low <= n);
        if i.checked_sub(1)
            .and_then(|i| self.runs.get(i))
            .is_some_and(|(_, high)| n <= *high)
        {
            return true;
        }
        // Some range has to take every byte.
        (0..self.width).any(|word| {
            let takes = |(place, byte): (usize, &u8)| {
                let at = (place * 256 + usize::from(*byte)) * self.width + word;
                self.bytes.get(at).copied().unwrap_or(0)
            };
            code.iter()
                .enumerate()
                .map(takes)
                .fold(u64::MAX, |all, w| all & w)
                != 0
        })
    }
}

/// The first four of `bytes` as a number, the first highest.
pub(crate) fn number(bytes: &[u8]) -> u32 {
    bytes
        .iter()
        .take(4)
        .fold(0, |n, byte| n << 8 | u32::from(*byte))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Numbers that look random, always the same.
    struct Random(u32);

    impl Random {
        fn below(&mut self, n: u32) -> u32 {
            self.0 = self.0.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (self.0 >> 8) % n
        }
    }

    /// What `Ranges` stands for, read the slow way.
    fn slow(given: &[(u32, u32, usize)], n: u32) -> Option<(u32, usize)> {
        given
            .iter()
            .rev()
            .find(|(first, last, _)| *first <= n && n <= *last)
            .map(|(first, _, v)| (*first, *v))
    }

    #[test]
    fn the_last_range_given_wins_everywhere() {
        let mut r = Random(7);
        for round in 0..300 {
            let given: Vec<(u32, u32, usize)> = (0..r.below(30) as usize)
                .map(|i| {
                    let first = r.below(100);
                    // Some are backwards, and hold nothing.
                    (first, (first + r.below(40)).saturating_sub(5), i)
                })
                .collect();
            let ranges = Ranges::new(given.clone());
            assert!(ranges.pieces.len() <= 2 * given.len());
            for n in 0..150 {
                let found = ranges.get(n).map(|(first, v)| (first, *v));
                assert_eq!(found, slow(&given, n), "round {round}, {n} in {given:?}");
            }
        }
    }

    #[test]
    fn ranges_reach_both_ends() {
        let r = Ranges::new(vec![(0, u32::MAX, 'a'), (u32::MAX, u32::MAX, 'b')]);
        assert_eq!(r.get(0), Some((0, &'a')));
        assert_eq!(r.get(u32::MAX - 1), Some((0, &'a')));
        assert_eq!(r.get(u32::MAX), Some((u32::MAX, &'b')));
        assert_eq!(Ranges::<u8>::default().get(0), None);
        assert_eq!(Ranges::new(vec![(5, 4, ())]).get(5), None);
    }

    #[test]
    fn a_code_space_is_what_its_ranges_say() {
        let mut r = Random(3);
        for round in 0..200 {
            let ranges: Vec<(Vec<u8>, Vec<u8>)> = (0..r.below(90))
                .map(|_| {
                    let length = 1 + r.below(4);
                    (0..length)
                        .map(|_| match r.below(4) {
                            0 => (0, 0xff),
                            1 => (2, 2),
                            // Sometimes backwards.
                            _ => (r.below(5) as u8, r.below(6) as u8),
                        })
                        .unzip()
                })
                .collect();
            let space = CodeSpace::new(&ranges, &Limits::default()).unwrap();
            for _ in 0..200 {
                let bytes: Vec<u8> = (0..1 + r.below(5)).map(|_| r.below(6) as u8).collect();
                let slow = (1..=4)
                    .find(|n| {
                        ranges.iter().any(|(low, high)| {
                            low.len() == *n
                                && bytes.len() >= *n
                                && low
                                    .iter()
                                    .zip(high)
                                    .zip(&bytes)
                                    .all(|((l, h), b)| l <= b && b <= h)
                        })
                    })
                    .unwrap_or_else(|| {
                        let shortest = ranges.iter().map(|(low, _)| low.len()).min();
                        shortest.unwrap_or(1).min(bytes.len())
                    });
                assert_eq!(
                    space.next(&bytes),
                    slow,
                    "round {round}: {bytes:?} in {ranges:?}"
                );
            }
        }
    }

    #[test]
    fn blocks_are_limited_and_runs_are_not() {
        let limits = Limits {
            max_code_space_blocks: 3,
            ..Limits::default()
        };
        let block = |n: u8| (vec![n, 0x40], vec![n + 1, 0xfc]);
        let mut ranges: Vec<_> = (0..3).map(block).collect();
        // The same again is one block, and runs are none.
        ranges.extend((0..3).map(block));
        ranges.extend((0..200).map(|n| (vec![n, 1], vec![n, 7])));
        assert!(CodeSpace::new(&ranges, &limits).is_ok());
        ranges.push(block(9));
        assert_eq!(
            CodeSpace::new(&ranges, &limits).unwrap_err(),
            Error::Limit(LimitKind::CodeSpaceBlocks)
        );
    }
}
