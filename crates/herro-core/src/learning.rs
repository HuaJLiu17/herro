//! Conservative vocabulary corrections and a visible, monotonic countdown.

use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::hash::Hash;
use std::sync::OnceLock;

/// One contiguous matching block. Matching order deliberately follows Python's
/// SequenceMatcher (earliest left index, then earliest right index on ties),
/// rather than substituting a minimum-edit-distance algorithm.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Block {
    pub(crate) a: usize,
    pub(crate) b: usize,
    pub(crate) size: usize,
}

fn longest<T: Eq + Hash>(
    a: &[T],
    b: &[T],
    index: &HashMap<&T, Vec<usize>>,
    lo_a: usize,
    hi_a: usize,
    lo_b: usize,
    hi_b: usize,
) -> Block {
    let mut best = Block {
        a: lo_a,
        b: lo_b,
        size: 0,
    };
    let mut previous: HashMap<usize, usize> = HashMap::new();
    for (i, value) in a.iter().enumerate().take(hi_a).skip(lo_a) {
        let mut current = HashMap::new();
        if let Some(positions) = index.get(value) {
            for &j in positions {
                if j < lo_b {
                    continue;
                }
                if j >= hi_b {
                    break;
                }
                let count = j
                    .checked_sub(1)
                    .and_then(|prev| previous.get(&prev))
                    .copied()
                    .unwrap_or(0)
                    + 1;
                current.insert(j, count);
                if count > best.size {
                    best = Block {
                        a: i + 1 - count,
                        b: j + 1 - count,
                        size: count,
                    };
                }
            }
        }
        previous = current;
    }
    // Popular elements can extend a block even when they were not indexed.
    // There are no explicit junk elements in either caller.
    while best.a > lo_a && best.b > lo_b && a[best.a - 1] == b[best.b - 1] {
        best.a -= 1;
        best.b -= 1;
        best.size += 1;
    }
    while best.a + best.size < hi_a
        && best.b + best.size < hi_b
        && a[best.a + best.size] == b[best.b + best.size]
    {
        best.size += 1;
    }
    best
}

pub(crate) fn matching_blocks<T: Eq + Hash>(a: &[T], b: &[T], autojunk: bool) -> Vec<Block> {
    let mut index: HashMap<&T, Vec<usize>> = HashMap::new();
    for (j, value) in b.iter().enumerate() {
        index.entry(value).or_default().push(j);
    }
    if autojunk && b.len() >= 200 {
        let popular_limit = b.len() / 100 + 1;
        index.retain(|_, positions| positions.len() <= popular_limit);
    }
    let mut ranges = vec![(0, a.len(), 0, b.len())];
    let mut matches = Vec::new();
    while let Some((lo_a, hi_a, lo_b, hi_b)) = ranges.pop() {
        let found = longest(a, b, &index, lo_a, hi_a, lo_b, hi_b);
        if found.size == 0 {
            continue;
        }
        matches.push(found);
        if lo_a < found.a && lo_b < found.b {
            ranges.push((lo_a, found.a, lo_b, found.b));
        }
        if found.a + found.size < hi_a && found.b + found.size < hi_b {
            ranges.push((found.a + found.size, hi_a, found.b + found.size, hi_b));
        }
    }
    matches.sort_by_key(|v| (v.a, v.b, v.size));
    let mut merged: Vec<Block> = Vec::new();
    for block in matches {
        if let Some(last) = merged.last_mut()
            && last.a + last.size == block.a
            && last.b + last.size == block.b
        {
            last.size += block.size;
            continue;
        }
        merged.push(block);
    }
    merged.push(Block {
        a: a.len(),
        b: b.len(),
        size: 0,
    });
    merged
}

pub(crate) fn similarity(a: &str, b: &str) -> f64 {
    let a: Vec<_> = a.chars().collect();
    let b: Vec<_> = b.chars().collect();
    let denominator = a.len() + b.len();
    if denominator == 0 {
        return 1.0;
    }
    let matches: usize = matching_blocks(&a, &b, true).iter().map(|v| v.size).sum();
    2.0 * matches as f64 / denominator as f64
}

fn grammar() -> &'static HashSet<&'static str> {
    static GRAMMAR: OnceLock<HashSet<&str>> = OnceLock::new();
    GRAMMAR.get_or_init(|| "a an the is was were are am be been not no yes never do did does can cannot could would should will may might must have has had i we you it monday tuesday wednesday thursday friday saturday sunday january february march april june july august september october november december working broken approved denied before after until unless"
        .split_whitespace().collect())
}

/// Return one settled 1-3-word replacement suitable for a scoped vocabulary
/// offer, or None for broad/grammatical/numeric/meaning-changing edits.
pub fn correction_pair(before: &str, after: &str) -> Option<(String, String)> {
    if before.is_empty()
        || after.is_empty()
        || before == after
        || before.chars().count().max(after.chars().count()) > 12_000
    {
        return None;
    }
    let a: Vec<_> = before
        .split(crate::context::python_whitespace)
        .filter(|v| !v.is_empty())
        .collect();
    let b: Vec<_> = after
        .split(crate::context::python_whitespace)
        .filter(|v| !v.is_empty())
        .collect();
    let (mut i, mut j) = (0, 0);
    let mut changed = None;
    for block in matching_blocks(&a, &b, false) {
        if i < block.a || j < block.b {
            // A pure insert/delete is never a vocabulary replacement. A second
            // distinct replacement also makes the whole edit ineligible.
            if changed.is_some() || i == block.a || j == block.b {
                return None;
            }
            changed = Some((i, block.a, j, block.b));
        }
        i = block.a + block.size;
        j = block.b + block.size;
    }
    let (i, end_a, j, end_b) = changed?;
    if !(1..=3).contains(&(end_a - i)) || !(1..=3).contains(&(end_b - j)) {
        return None;
    }
    let old = a[i..end_a]
        .join(" ")
        .trim_matches(|c| ".,;:!?\"".contains(c))
        .to_owned();
    let new = b[j..end_b]
        .join(" ")
        .trim_matches(|c| ".,;:!?\"".contains(c))
        .to_owned();
    let old_fold = crate::context::casefold(&old);
    let new_fold = crate::context::casefold(&new);
    if old_fold == new_fold || old.chars().count().max(new.chars().count()) > 120 {
        return None;
    }
    static PHRASE: OnceLock<Regex> = OnceLock::new();
    // Python [^\W\d_] permits letters and nondecimal numeric characters.
    // Its \w differs from Rust's \w, so enumerate these categories explicitly.
    let valid = PHRASE.get_or_init(|| {
        Regex::new(r"^[\p{L}\p{Nl}\p{No}][\p{L}\p{N}_'’ -]*$").expect("fixed correction pattern")
    });
    if !valid.is_match(&old) || !valid.is_match(&new) {
        return None;
    }
    if old_fold.split_whitespace().any(|v| grammar().contains(v))
        || new_fold.split_whitespace().any(|v| grammar().contains(v))
        || similarity(&old_fold, &new_fold) < 0.45
    {
        return None;
    }
    Some((old, new))
}

/// The recently inserted span in one bounded editable field. Normalize browser
/// whitespace without changing letters, punctuation or case; reject ambiguity.
#[derive(Clone, Debug)]
pub struct CorrectionRegion {
    prefix: String,
    suffix: String,
    text: String,
}
fn field_words(text: &str) -> String {
    text.split(crate::context::python_whitespace)
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}
impl CorrectionRegion {
    pub fn new(field: &str, inserted: &str) -> Option<Self> {
        if field.chars().count() > 12_000 || inserted.chars().count() > 1000 {
            return None;
        }
        let field = field_words(field);
        let text = field_words(inserted);
        if text.is_empty() {
            return None;
        }
        let mut positions = field.match_indices(&text).filter(|(start, _)| {
            (*start == 0 || field[..*start].ends_with(' '))
                && (*start + text.len() == field.len()
                    || field[*start + text.len()..].starts_with(' '))
        });
        let (start, _) = positions.next()?;
        if positions.next().is_some() {
            return None;
        }
        Some(Self {
            prefix: field[..start].to_owned(),
            suffix: field[start + text.len()..].to_owned(),
            text,
        })
    }
    pub fn edited(&self, field: &str) -> Option<String> {
        if field.chars().count() > 12_000 {
            return None;
        }
        Some(
            field_words(field)
                .strip_prefix(&self.prefix)?
                .strip_suffix(&self.suffix)?
                .to_owned(),
        )
    }
    pub fn pair(&self, edited: &str) -> Option<(String, String)> {
        correction_pair(&self.text, edited)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CountdownOutcome {
    Accepted,
    Denied,
    Cancelled,
}

/// Core-owned timer: only fresh visible heartbeats consume the denial window.
/// No operating-system clock or UI object is used in this deterministic state.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Countdown {
    remaining_ms: u64,
    last_ms: u64,
    last_visible: bool,
    outcome: Option<CountdownOutcome>,
}

impl Countdown {
    pub fn new(seconds: u64, now_ms: u64) -> Self {
        Self {
            remaining_ms: seconds.clamp(5, 60) * 1000,
            last_ms: now_ms,
            last_visible: true,
            outcome: None,
        }
    }

    pub fn heartbeat(&mut self, visible: bool, now_ms: u64) -> Option<CountdownOutcome> {
        let elapsed = now_ms.checked_sub(self.last_ms);
        self.last_ms = now_ms;
        if self.outcome.is_some() {
            return None;
        }
        if visible
            && self.last_visible
            && let Some(elapsed) = elapsed.filter(|v| *v < 1500)
        {
            self.remaining_ms = self.remaining_ms.saturating_sub(elapsed);
        }
        self.last_visible = visible;
        if self.remaining_ms == 0 {
            self.accept()
        } else {
            None
        }
    }

    fn finish(&mut self, outcome: CountdownOutcome) -> Option<CountdownOutcome> {
        if self.outcome.is_some() {
            return None;
        }
        self.outcome = Some(outcome);
        Some(outcome)
    }

    pub fn accept(&mut self) -> Option<CountdownOutcome> {
        self.finish(CountdownOutcome::Accepted)
    }
    pub fn deny(&mut self) -> Option<CountdownOutcome> {
        self.finish(CountdownOutcome::Denied)
    }
    pub fn cancel(&mut self) -> Option<CountdownOutcome> {
        self.finish(CountdownOutcome::Cancelled)
    }
    pub fn remaining_ms(&self) -> u64 {
        self.remaining_ms
    }
    pub fn remaining_seconds(&self) -> u64 {
        self.remaining_ms.div_ceil(1000)
    }
    pub fn outcome(&self) -> Option<CountdownOutcome> {
        self.outcome
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn region_handles_browser_spaces_lines_and_caret_independent_text() {
        let region =
            CorrectionRegion::new("Earlier.\nAsk Ruber.\u{a0}\nLater.", "Ask Ruber. ").unwrap();
        let edited = region
            .edited("Earlier.\r\nAsk Rupert.\u{202f}\nLater.")
            .unwrap();
        assert_eq!(
            region.pair(&edited),
            Some(("Ruber".into(), "Rupert".into()))
        );
        assert!(
            region
                .edited("Changed earlier. Ask Rupert. Later.")
                .is_none()
        );
        assert!(
            region
                .edited("Earlier. Ask Rupert. Changed later.")
                .is_none()
        );
    }
    #[test]
    fn region_rejects_ambiguous_unbounded_or_partial_word_matches() {
        assert!(CorrectionRegion::new("Ruber Ruber", "Ruber").is_none());
        assert!(CorrectionRegion::new("McRuber", "Ruber").is_none());
        assert!(CorrectionRegion::new("Ruberford", "Ruber").is_none());
        assert!(CorrectionRegion::new(" ", " ").is_none());
        assert!(CorrectionRegion::new(&"x".repeat(12_001), "x").is_none());
        let region = CorrectionRegion::new("Ruber", "Ruber").unwrap();
        assert!(region.edited(&"x".repeat(12_001)).is_none());
        assert!(region.pair("Ruber added words").is_none());
    }

    #[test]
    fn baseline_correction_examples() {
        for (before, after, expected) in [
            (
                "Ask Ruber to inspect it.",
                "Ask Rupert to inspect it.",
                Some(("Ruber", "Rupert")),
            ),
            (
                "Ask cloud code to inspect it.",
                "Ask Claude Code to inspect it.",
                Some(("cloud code", "Claude Code")),
            ),
            ("The pump is running.", "The pump is not running.", None),
            ("Approve it.", "Do not approve it.", None),
            ("Go Tuesday.", "Go Thursday.", None),
            ("The pump is working.", "The pump was working.", None),
            ("Same text.", "Same text!", None),
            ("", "New text", None),
            ("Ask STRASSE.", "Ask Straße.", None),
            (
                "Ask Ruber and cloud code.",
                "Ask Rupert and Claude Code.",
                None,
            ),
            ("Ask 12.", "Ask 14.", None),
        ] {
            assert_eq!(
                correction_pair(before, after),
                expected.map(|(a, b)| (a.to_owned(), b.to_owned()))
            );
        }
    }

    #[test]
    fn matcher_tie_breaks_like_sequence_matcher() {
        assert_eq!(similarity("tide", "diet"), 0.25);
        assert_eq!(similarity("diet", "tide"), 0.5);
        assert_eq!(
            matching_blocks(&["a", "b", "a"], &["b", "a", "b"], false),
            vec![
                Block {
                    a: 0,
                    b: 1,
                    size: 2
                },
                Block {
                    a: 3,
                    b: 3,
                    size: 0
                }
            ]
        );
        assert_eq!(
            similarity(
                &format!("x{}", "s".repeat(238)),
                &format!("{}y", "s".repeat(238))
            ),
            0.0
        );
    }

    #[test]
    fn countdown_accepts_once_and_denial_is_terminal() {
        let mut countdown = Countdown::new(5, 0);
        for i in 1..10 {
            assert_eq!(countdown.heartbeat(true, i * 500), None);
        }
        assert_eq!(
            countdown.heartbeat(true, 5000),
            Some(CountdownOutcome::Accepted)
        );
        assert_eq!(countdown.accept(), None);
        assert_eq!(countdown.deny(), None);
        let mut denied = Countdown::new(10, 0);
        assert_eq!(denied.deny(), Some(CountdownOutcome::Denied));
        assert_eq!(denied.heartbeat(true, 1000), None);
        assert_eq!(denied.remaining_ms(), 10000);
    }

    #[test]
    fn hidden_suspend_backwards_clock_and_cancel_do_not_learn() {
        let mut countdown = Countdown::new(5, 0);
        assert_eq!(countdown.heartbeat(false, 1000), None);
        assert_eq!(countdown.heartbeat(true, 1100), None);
        assert_eq!(countdown.remaining_ms(), 5000);
        assert_eq!(countdown.heartbeat(true, 30000), None);
        assert_eq!(countdown.heartbeat(true, 29000), None);
        assert_eq!(countdown.remaining_ms(), 5000);
        assert_eq!(countdown.heartbeat(true, 29500), None);
        assert_eq!(countdown.remaining_ms(), 4500);
        assert_eq!(countdown.cancel(), Some(CountdownOutcome::Cancelled));
        assert_eq!(countdown.heartbeat(true, 30000), None);
        assert_eq!(countdown.remaining_seconds(), 5);
    }
}
