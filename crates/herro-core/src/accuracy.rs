//! Case/punctuation-normalized word error rate for explicit Accuracy comparisons.

use regex::Regex;
use std::sync::OnceLock;

/// Calculate substitutions + deletions + insertions divided by reference words.
/// Empty references retain Python's denominator of one, so insertions remain
/// visible rather than becoming an undefined score.
pub fn error_rate(reference: &str, hypothesis: &str) -> f64 {
    static WORD: OnceLock<Regex> = OnceLock::new();
    // Python re \w is letters/numbers/underscore, unlike Rust's broader \w
    // which also includes combining marks and connector punctuation.
    let pattern =
        WORD.get_or_init(|| Regex::new(r"[\p{L}\p{N}_]+").expect("fixed Python word pattern"));
    let left = crate::context::casefold(reference);
    let right = crate::context::casefold(hypothesis);
    let a: Vec<_> = pattern.find_iter(&left).map(|m| m.as_str()).collect();
    let b: Vec<_> = pattern.find_iter(&right).map(|m| m.as_str()).collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, word) in a.iter().enumerate() {
        let mut previous = row[0];
        row[0] = i + 1;
        for (j, other) in b.iter().enumerate() {
            let above = row[j + 1];
            row[j + 1] = (row[j] + 1)
                .min(above + 1)
                .min(previous + usize::from(word != other));
            previous = above;
        }
    }
    row[b.len()] as f64 / a.len().max(1) as f64
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn baseline_error_rates() {
        assert_eq!(
            error_rate("Check unit twelve and unit fourteen.", "Check unit twelve."),
            0.5
        );
        assert_eq!(error_rate("Hello, Herro!", "hello herro"), 0.0);
        assert_eq!(error_rate("The fan is running", "The fan is stopped"), 0.25);
        assert_eq!(error_rate("Straße", "STRASSE"), 0.0);
        assert_eq!(error_rate("Ა", "ა"), 0.0);
        assert_eq!(error_rate("", "new words"), 2.0);
        assert_eq!(error_rate("e\u{301}clair", "e clair"), 0.0);
    }
}
