//! Conservative local detail checks and Python-compatible sequence matching.

use crate::app_context::casefold;
use fancy_regex::Regex as FancyRegex;
use regex::Regex;
use std::collections::{HashMap, HashSet};
use std::hash::Hash;
use std::sync::LazyLock;

const WORD_CLASS: &str = r"[\p{L}\p{N}_]";
const NEGATION_PATTERN: &str = r"(?i)(?<![\p{L}\p{N}_])(?:not|never|no|cannot|can't|don't|doesn't|didn't|won't|wouldn't|isn't|wasn't|aren't|weren't|without)(?![\p{L}\p{N}_])";
const CALENDAR_PATTERN: &str = r"(?i)(?<![\p{L}\p{N}_])(?:monday|tuesday|wednesday|thursday|friday|saturday|sunday|january|february|march|april|may|june|july|august|september|october|november|december)(?![\p{L}\p{N}_])";
static NEGATION: LazyLock<FancyRegex> =
    LazyLock::new(|| FancyRegex::new(NEGATION_PATTERN).expect("constant negation pattern"));
static CALENDAR: LazyLock<FancyRegex> =
    LazyLock::new(|| FancyRegex::new(CALENDAR_PATTERN).expect("constant calendar pattern"));
static NUMBERS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?:-\$|\$-?|-)?\d+(?:[.,:/-]\d+)*%?").expect("constant numeric pattern")
});
static WORDS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"[\p{L}\p{Nl}\p{No}]+(?:['’][\p{L}\p{Nl}\p{No}]+)?").expect("constant word pattern")
});
static LITERALS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"https?://[^\s\x1c-\x1f]+|[\p{L}\p{N}_.+\-]+@[\p{L}\p{N}_.\-]+\.[A-Za-z]{2,}")
        .expect("constant literal pattern")
});

/// Translate the word-boundary and whitespace definitions used by the original
/// Python patterns. Rust's Unicode `\w` additionally contains combining marks.
pub fn python_regex(pattern: &str) -> FancyRegex {
    const BOUNDARY: &str =
        r"(?:(?<![\p{L}\p{N}_])(?=[\p{L}\p{N}_])|(?<=[\p{L}\p{N}_])(?![\p{L}\p{N}_]))";
    let pattern = pattern
        .replace(r"\b", BOUNDARY)
        .replace(r"\s", r"[\s\x1c-\x1f]");
    FancyRegex::new(&pattern).expect("constant translated Python pattern")
}

pub fn python_trim(text: &str) -> &str {
    text.trim_matches(|ch: char| ch.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&ch))
}

pub fn words(text: &str) -> Vec<String> {
    WORDS
        .find_iter(&casefold(text))
        .map(|item| item.as_str().to_owned())
        .collect()
}

fn counter<T: Eq + Hash>(items: impl IntoIterator<Item = T>) -> HashMap<T, usize> {
    let mut counts = HashMap::new();
    for item in items {
        *counts.entry(item).or_insert(0) += 1;
    }
    counts
}

pub fn literal_values(text: &str) -> Vec<&str> {
    LITERALS.find_iter(text).map(|item| item.as_str()).collect()
}

pub fn resolve_numeric_corrections(text: &str) -> String {
    static CORRECTION: LazyLock<FancyRegex> = LazyLock::new(|| {
        python_regex(
            r"(?i)\b(\d+(?:[.,:/-]\d+)*|Monday|Tuesday|Wednesday|Thursday|Friday|Saturday|Sunday)[, ]+(?:no[, ]+)?(?:actually|sorry|I mean|make that)[, ]+(\d+(?:[.,:/-]\d+)*|Monday|Tuesday|Wednesday|Thursday|Friday|Saturday|Sunday)\b",
        )
    });
    CORRECTION.replace_all(text, "$2").into_owned()
}

pub fn has_negation(text: &str) -> bool {
    NEGATION.is_match(text).unwrap_or(false)
}

fn contains_term(text: &str, term: &str, insensitive: bool) -> bool {
    let prefix = if insensitive { "(?i)" } else { "" };
    let pattern = format!(
        "{prefix}(?<!{WORD_CLASS}){}(?!{WORD_CLASS})",
        regex::escape(term)
    );
    FancyRegex::new(&pattern).is_ok_and(|regex| regex.is_match(text).unwrap_or(false))
}

pub fn detail_problem(
    source: &str,
    candidate: &str,
    corrections: bool,
    vocabulary: &[String],
) -> String {
    let source = if corrections {
        resolve_numeric_corrections(source)
    } else {
        source.to_owned()
    };
    static DAMAGE: LazyLock<FancyRegex> =
        LazyLock::new(|| python_regex(r"(?i)\bundamaged\b|\bintact\b"));
    static LIST: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?m)^[\s\x1c-\x1f]*\d+[.)][\s\x1c-\x1f]+").expect("constant list pattern")
    });
    let source = DAMAGE.replace_all(&source, "no damage");
    let candidate = DAMAGE.replace_all(candidate, "no damage");
    let candidate = LIST.replace_all(&candidate, "");
    let normalized_source = crate::numbers::normalize(&source);
    let normalized_candidate = crate::numbers::normalize(&candidate);
    if crate::numbers::math_fingerprints(&normalized_source)
        != crate::numbers::math_fingerprints(&normalized_candidate)
    {
        return "An arithmetic operator or operand order was changed".into();
    }
    let numeric = |text: &str, source_side: bool| {
        let normalized = crate::numbers::normalize(text);
        let normalized = if source_side && corrections {
            resolve_numeric_corrections(&normalized)
        } else {
            normalized
        };
        counter(
            NUMBERS
                .find_iter(&normalized)
                .map(|m| m.as_str().replace(',', "").replace("$-", "-$")),
        )
    };
    if numeric(&source, true) != numeric(&candidate, false) {
        return "A quantity or date was added, removed or changed".into();
    }
    let calendar = |text: &str| {
        counter(
            CALENDAR
                .find_iter(text)
                .filter_map(Result::ok)
                .map(|m| m.as_str().to_lowercase()),
        )
    };
    if calendar(&source) != calendar(&candidate) {
        return "A day or month was added, removed or changed".into();
    }
    if literal_values(&source)
        .iter()
        .any(|literal| !candidate.contains(literal.trim_end_matches(['.', ',', ';', '!', '?'])))
    {
        return "A link or email address changed".into();
    }
    for found in NEGATION.find_iter(&source).filter_map(Result::ok) {
        let tail = source[found.end()..]
            .split(['.', '!', '?', ';', '\n'])
            .next()
            .unwrap_or("");
        let anchors: HashSet<_> = words(tail)
            .into_iter()
            .filter(|word| {
                !matches!(
                    word.as_str(),
                    "the" | "a" | "an" | "to" | "be" | "been" | "have" | "has" | "it"
                )
            })
            .take(3)
            .collect();
        if !anchors.is_empty()
            && !candidate.split(['.', '!', '?', ';', '\n']).any(|clause| {
                has_negation(clause) && words(clause).iter().any(|word| anchors.contains(word))
            })
        {
            return "Negation changed its meaning".into();
        }
    }
    if has_negation(&source) != has_negation(&candidate) {
        return "Negation was added or removed".into();
    }
    for term in vocabulary {
        if contains_term(&source, term, true) && !contains_term(&candidate, term, true) {
            return "A dictionary name or phrase changed".into();
        }
    }
    String::new()
}

/// The edit interval indices are token indices, never UTF-8 byte offsets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Opcode {
    pub tag: &'static str,
    pub i1: usize,
    pub i2: usize,
    pub j1: usize,
    pub j2: usize,
}

fn matching_blocks<T: Eq + Hash>(a: &[T], b: &[T], autojunk: bool) -> Vec<(usize, usize, usize)> {
    let mut positions: HashMap<&T, Vec<usize>> = HashMap::new();
    for (index, value) in b.iter().enumerate() {
        positions.entry(value).or_default().push(index);
    }
    if autojunk && b.len() >= 200 {
        let popularity = b.len() / 100 + 1;
        positions.retain(|_, indices| indices.len() <= popularity);
    }
    let mut queue = vec![(0, a.len(), 0, b.len())];
    let mut matches = Vec::new();
    while let Some((alo, ahi, blo, bhi)) = queue.pop() {
        let (mut besti, mut bestj, mut size) = (alo, blo, 0);
        let mut lengths: HashMap<usize, usize> = HashMap::new();
        for (i, value) in a.iter().enumerate().take(ahi).skip(alo) {
            let mut next = HashMap::new();
            if let Some(indices) = positions.get(value) {
                for &j in indices {
                    if j < blo {
                        continue;
                    }
                    if j >= bhi {
                        break;
                    }
                    let length = if j == 0 {
                        1
                    } else {
                        lengths.get(&(j - 1)).copied().unwrap_or(0) + 1
                    };
                    next.insert(j, length);
                    if length > size {
                        besti = i + 1 - length;
                        bestj = j + 1 - length;
                        size = length;
                    }
                }
            }
            lengths = next;
        }
        while besti > alo && bestj > blo && a[besti - 1] == b[bestj - 1] {
            besti -= 1;
            bestj -= 1;
            size += 1;
        }
        while besti + size < ahi && bestj + size < bhi && a[besti + size] == b[bestj + size] {
            size += 1;
        }
        if size > 0 {
            matches.push((besti, bestj, size));
            if alo < besti && blo < bestj {
                queue.push((alo, besti, blo, bestj));
            }
            if besti + size < ahi && bestj + size < bhi {
                queue.push((besti + size, ahi, bestj + size, bhi));
            }
        }
    }
    matches.sort_unstable();
    let mut merged: Vec<(usize, usize, usize)> = Vec::new();
    for (i, j, n) in matches {
        if let Some(last) = merged.last_mut()
            && last.0 + last.2 == i
            && last.1 + last.2 == j
        {
            last.2 += n;
            continue;
        }
        merged.push((i, j, n));
    }
    merged.push((a.len(), b.len(), 0));
    merged
}

pub fn sequence_opcodes<T: Eq + Hash>(a: &[T], b: &[T]) -> Vec<Opcode> {
    let (mut i, mut j) = (0, 0);
    let mut result = Vec::new();
    for (ai, bj, size) in matching_blocks(a, b, false) {
        let tag = if i < ai && j < bj {
            "replace"
        } else if i < ai {
            "delete"
        } else if j < bj {
            "insert"
        } else {
            ""
        };
        if !tag.is_empty() {
            result.push(Opcode {
                tag,
                i1: i,
                i2: ai,
                j1: j,
                j2: bj,
            });
        }
        i = ai + size;
        j = bj + size;
        if size > 0 {
            result.push(Opcode {
                tag: "equal",
                i1: ai,
                i2: i,
                j1: bj,
                j2: j,
            });
        }
    }
    result
}

pub fn sequence_ratio<T: Eq + Hash>(a: &[T], b: &[T]) -> f64 {
    ratio_with_autojunk(a, b, false)
}

fn ratio_with_autojunk<T: Eq + Hash>(a: &[T], b: &[T], autojunk: bool) -> f64 {
    let length = a.len() + b.len();
    if length == 0 {
        return 1.0;
    }
    let matched: usize = matching_blocks(a, b, autojunk)
        .iter()
        .map(|block| block.2)
        .sum();
    (2 * matched) as f64 / length as f64
}

pub fn string_ratio(a: &str, b: &str) -> f64 {
    ratio_with_autojunk(
        &a.chars().collect::<Vec<_>>(),
        &b.chars().collect::<Vec<_>>(),
        true,
    )
}

pub fn substantial_edit(source: &str, candidate: &str) -> bool {
    let left = words(source);
    let right = words(candidate);
    if left == right {
        return false;
    }
    static CAPITALS: LazyLock<FancyRegex> = LazyLock::new(|| {
        FancyRegex::new(r"(?<![\p{L}\p{N}_])[A-Z][a-z]+(?![\p{L}\p{N}_])|(?<![\p{L}\p{N}_])[A-Z]{2,}(?![\p{L}\p{N}_])").expect("constant capitals pattern")
    });
    let capitals = |text: &str| {
        counter(
            CAPITALS
                .find_iter(text)
                .filter_map(Result::ok)
                .map(|m| m.as_str().to_owned()),
        )
    };
    static CONDITIONS: LazyLock<FancyRegex> = LazyLock::new(|| {
        FancyRegex::new(r"(?i)(?<![\p{L}\p{N}_])(?:if|unless|until|provided|only|before|after|might|may)(?![\p{L}\p{N}_])").expect("constant conditional pattern")
    });
    sequence_ratio(&left, &right) < 0.80
        || capitals(source) != capitals(candidate)
        || has_negation(source)
        || CONDITIONS.is_match(source).unwrap_or(false)
}

pub fn contextual_name_only(source: &str, candidate: &str, reference: &str) -> bool {
    static TOKENS: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"[\p{L}\p{N}_]+").expect("constant token pattern"));
    let left: Vec<_> = TOKENS.find_iter(source).map(|m| m.as_str()).collect();
    let right: Vec<_> = TOKENS.find_iter(candidate).map(|m| m.as_str()).collect();
    let a: Vec<_> = left.iter().map(|word| casefold(word)).collect();
    let b: Vec<_> = right.iter().map(|word| casefold(word)).collect();
    let changes: Vec<_> = sequence_opcodes(&a, &b)
        .into_iter()
        .filter(|op| op.tag != "equal")
        .collect();
    if changes.len() != 1 {
        return false;
    }
    let change = &changes[0];
    if change.tag != "replace" || change.i2 - change.i1 != 1 || change.j2 - change.j1 != 1 {
        return false;
    }
    let old = left[change.i1];
    let new = right[change.j1];
    let old_folded = casefold(old);
    let new_folded = casefold(new);
    old.chars().next().is_some_and(char::is_uppercase)
        && new.chars().next().is_some_and(char::is_uppercase)
        && !matches!(
            old_folded.as_str(),
            "pay"
                | "say"
                | "tell"
                | "ask"
                | "send"
                | "check"
                | "inspect"
                | "approve"
                | "reject"
                | "do"
                | "not"
                | "can"
                | "will"
                | "get"
                | "open"
                | "close"
        )
        && string_ratio(&old_folded, &new_folded) >= 0.5
        && contains_term(reference, new, false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_corrections_only_replace_values() {
        assert_eq!(
            resolve_numeric_corrections("Set it to 5, actually 6."),
            "Set it to 6."
        );
        assert_eq!(
            resolve_numeric_corrections("Book Tuesday, no, make that Thursday."),
            "Book Thursday."
        );
        assert_eq!(
            resolve_numeric_corrections("Inspect pump, actually valve."),
            "Inspect pump, actually valve."
        );
    }

    #[test]
    fn detail_checks_preserve_numbers_negation_calendar_and_names() {
        for (source, candidate) in [
            ("Check unit 12 and unit 14.", "Check unit 12."),
            (
                "Do not approve the estimate. The pump is running.",
                "Approve the estimate. The pump is not running.",
            ),
            (
                "Inspect the roof on Tuesday.",
                "Inspect the roof on Thursday.",
            ),
            ("The cost is $12.50.", "The cost is $1250."),
            ("Visit https://example.com/a", "Visit https://example.com/b"),
        ] {
            assert!(!detail_problem(source, candidate, true, &[]).is_empty());
        }
        assert!(detail_problem("Set it to 5, actually 6.", "Set it to 6.", true, &[]).is_empty());
        assert!(
            detail_problem(
                "Check the pump and call the vendor.",
                "1. Check the pump.\n2. Call the vendor.",
                true,
                &[]
            )
            .is_empty()
        );
        assert!(!detail_problem("Ask Jev.", "Ask Jeff.", false, &["Jev".into()]).is_empty());
        assert!(
            detail_problem("The case is intact.", "The case has no damage.", false, &[]).is_empty()
        );
    }

    #[test]
    fn difflib_matching_and_name_exception() {
        let left: Vec<_> = "qabxcd".chars().collect();
        let right: Vec<_> = "abycdf".chars().collect();
        let ops = sequence_opcodes(&left, &right);
        assert_eq!(
            ops.iter().map(|op| op.tag).collect::<Vec<_>>(),
            ["delete", "equal", "replace", "equal", "insert"]
        );
        assert_eq!(sequence_ratio::<char>(&[], &[]), 1.0);
        assert!(contextual_name_only(
            "Tell Jeff to review it.",
            "Tell Jev to review it.",
            "Jev reviews the video."
        ));
        assert!(!contextual_name_only(
            "Tell Jeff to review it.",
            "Tell Jev to approve it.",
            "Jev reviews the video."
        ));
        assert!(!contextual_name_only("Pay Jeff.", "Say Jeff.", "Say Jeff."));
        assert!(!substantial_edit("Same text.", "same text!"));
        assert!(substantial_edit("Do not approve it.", "Do not accept it."));
    }

    #[test]
    fn money_percent_and_fraction_fingerprints_preserve_units_sign_and_value() {
        for (source, candidate) in [
            ("twelve dollars and fifty cents", "$12.50"),
            ("minus twelve dollars and fifty cents", "-$12.50"),
            ("negative twelve point five dollars", "-$12.50"),
            ("fifty cents", "$0.50"),
            ("twenty-five percent", "25%"),
            ("one out of four", "1/4"),
            ("two out of four", "2/4"),
        ] {
            assert!(
                crate::writing::safe_dictation(source, candidate),
                "{source} => {candidate}"
            );
        }
        for (source, candidate) in [
            ("twelve dollars and fifty cents", "$12.51"),
            ("minus twelve dollars and fifty cents", "$12.50"),
            ("twelve dollars and fifty cents", "-$12.50"),
            ("-$12.50", "$12.50"),
            ("$12.50", "12.50"),
            ("25%", "25"),
            ("twenty-five percent", "26%"),
            ("one out of four", "1/5"),
            ("two out of four", "1/4"),
            ("one out of four", "4/1"),
        ] {
            assert!(
                !crate::writing::safe_dictation(source, candidate),
                "{source} => {candidate}"
            );
        }
    }

    #[test]
    fn arithmetic_fingerprints_preserve_operator_and_operand_order() {
        for (source, candidate) in [
            ("thirteen minus fifty", "13 - 50"),
            ("13 -50", "13 - 50"),
            ("thirteen minus negative fifty", "13 - -50"),
            ("one plus one", "1 + 1"),
            ("one divided by one", "1 / 1"),
            ("one multiplied by one", "1 x 1"),
            ("one fourth", "1/4"),
        ] {
            assert!(
                crate::writing::safe_dictation(source, candidate),
                "{source} => {candidate}"
            );
        }
        for (source, candidate) in [
            ("13 - 50", "13 50"),
            ("13 - 50", "50 - 13"),
            ("13 - -50", "13 - 50"),
            ("1 + 1", "1 - 1"),
            ("1 x 1", "1 / 1"),
            ("1 + 2 x 3", "1 x 2 + 3"),
        ] {
            assert!(
                !crate::writing::safe_dictation(source, candidate),
                "{source} => {candidate}"
            );
        }
    }
}
