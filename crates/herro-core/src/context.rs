//! Deterministic fitting of a transcript to the text surrounding its caret.
//!
//! Windows spelling is supplied as plain ordinary-word strings. This module
//! neither reads the desktop nor calls the Windows spelling service itself.

use regex::Regex;
use serde_json::Value;
use std::collections::HashSet;
use std::sync::OnceLock;

/// The shared full-fold mapping matches the retained Python 3.12 Unicode table.
pub fn casefold(text: &str) -> String {
    crate::app_context::casefold(text)
}

const COMMON_WORD_TEXT: &str = "
a about above after again against all almost also although always am an and another any anyone anything
are around as at back be because been before being below between both but by can could did do does doing
done down during each either else even ever every everything few for from further get gets getting give
go goes going gone good got had has have having he her here hers herself him himself his how however if
in instead into is it its itself just keep kind last least less let like likely made make makes many may
maybe me might mine more most much must my myself need never new next no nor not nothing now of off often
on once one only onto or other others otherwise our ours ourselves out over own perhaps please pretty
quite rather really right said same say says see seems she should since so some something sometimes soon
still such sure take than thank thanks that the their theirs them themselves then there these they thing
things think this those though through thus to together too toward towards under unless until up upon us
use used using usually very want wants was way we well were what whatever when where whether which while
who whom whose why will with within without would yeah yes yet you your yours yourself yourselves
actually again already anyway basically because currently definitely especially exactly finally first
generally hopefully instead just literally mostly obviously probably quickly really recently second
simply specifically suddenly then therefore third totally typically ultimately
add added adding adds ask asked asking asks build building builds built call called calling calls
change changed changes changing check checked checking checks close closed closes closing come came
comes coming create created creates creating delete deleted deletes deleting fail failed failing fails
find finding finds found fix fixed fixes fixing gave given gives giving help helped helping helps
keep keeping keeps kept knew know knowing known knows left look looked looking looks mean meaning
means meant move moved moves moving open opened opening opens pass passed passes passing play played
playing plays put puts putting ran read reading reads remove removed removes removing run running runs
send sending sends sent set sets setting show showed showing shows start started starting starts
stop stopped stopping stops take taken takes taking tell telling tells told test tested testing tests
tried tries try trying turn turned turning turns update updated updates updating wait waited waiting
waits work worked working works write writes writing written wrote
able available big different high important long low old possible short small
";

/// Words that are ordinary even when the target application's spelling is absent.
pub fn common_words() -> &'static HashSet<String> {
    static WORDS: OnceLock<HashSet<String>> = OnceLock::new();
    WORDS.get_or_init(|| {
        COMMON_WORD_TEXT
            .split_whitespace()
            .map(str::to_owned)
            .collect()
    })
}

fn starts_sentence(before: &str) -> bool {
    static BULLET: OnceLock<Regex> = OnceLock::new();
    static END: OnceLock<Regex> = OnceLock::new();
    let bullet = BULLET
        .get_or_init(|| Regex::new(r"(?:^|\n)[ \t]*[-*•][ \t]+$").expect("fixed bullet pattern"));
    if bullet.is_match(before) {
        return true;
    }
    let before = before.trim_end_matches([' ', '\t']);
    before.is_empty()
        || before.ends_with('\n')
        || END
            .get_or_init(|| Regex::new(r#"[.!?…]["'”’)\]]*$"#).expect("fixed sentence-end pattern"))
            .is_match(before)
}

fn capitalize(text: &str, keep: &[String]) -> String {
    static ALPHA: OnceLock<Regex> = OnceLock::new();
    let first = text
        .split(python_whitespace)
        .find(|s| !s.is_empty())
        .unwrap_or("")
        .trim_end_matches(|c| ".,!?;:\"'”’)]}".contains(c));
    let lower = first.chars().next().is_some_and(char::is_lowercase);
    let alpha = ALPHA.get_or_init(|| Regex::new(r"^\p{L}+$").expect("fixed alphabetic pattern"));
    if !first.is_empty()
        && keep.iter().any(|v| v == first)
        && lower
        && !(alpha.is_match(first) && python_lowercase(first))
    {
        return text.to_owned();
    }
    match text.chars().next() {
        Some(c) => c.to_uppercase().collect::<String>() + &text[c.len_utf8()..],
        None => String::new(),
    }
}

fn python_lowercase(text: &str) -> bool {
    let mut cased = false;
    for c in text.chars() {
        if c.is_uppercase() || (c.to_lowercase().collect::<String>() != c.to_string()) {
            return false;
        }
        cased |= c.is_lowercase();
    }
    cased
}

/// Match the Python baseline's whitespace handling, including its four separators.
pub(crate) fn python_whitespace(c: char) -> bool {
    c.is_whitespace() || matches!(c, '\u{1c}'..='\u{1f}')
}

fn lowercase_first_word(text: &str, keep: &[String], ordinary: &[String]) -> String {
    let end = text
        .find(|c: char| !c.is_ascii_alphabetic())
        .unwrap_or(text.len());
    if end == 0 {
        return text.to_owned();
    }
    let (word, rest) = text.split_at(end);
    if word == "A" {
        return "a".to_owned() + rest;
    }
    let title = word.len() >= 2
        && word.as_bytes()[0].is_ascii_uppercase()
        && word.as_bytes()[1..].iter().all(u8::is_ascii_lowercase);
    if !title || keep.iter().any(|v| v == word) {
        return text.to_owned();
    }
    let lower = word.to_lowercase();
    if common_words().contains(&lower) || ordinary.iter().any(|v| v == &lower) {
        lower + rest
    } else {
        text.to_owned()
    }
}

fn digit(c: char) -> bool {
    // Python str.isdigit includes decimal digits and compatibility superscript/
    // circled forms, but excludes fractional numerals (which are only numeric).
    static DIGIT: OnceLock<Regex> = OnceLock::new();
    DIGIT
        .get_or_init(|| Regex::new(r"^\p{Nd}$").expect("fixed digit pattern"))
        .is_match(&c.to_string())
        || matches!(c as u32,
            0x00B2..=0x00B3 | 0x00B9 | 0x1369..=0x1371 | 0x19DA |
            0x2070 | 0x2074..=0x2079 | 0x2080..=0x2089 | 0x2460..=0x2468 |
            0x2474..=0x247C | 0x2488..=0x2490 | 0x24EA | 0x24F5..=0x24FD |
            0x24FF | 0x2776..=0x277E | 0x2780..=0x2788 | 0x278A..=0x2792 |
            0x10A40..=0x10A43 | 0x10E60..=0x10E68 | 0x11052..=0x1105A |
            0x1F100..=0x1F10A)
}

/// Return text ready for insertion. Context keys are `before`, `after`, and
/// `selected`; missing keys have the same empty defaults as WritingContext.
pub fn fit(
    text: &str,
    ctx: Option<&Value>,
    trailing: bool,
    keep: &[String],
    ordinary: &[String],
) -> String {
    let text = text.trim_matches(python_whitespace);
    if text.is_empty() {
        return String::new();
    }
    let Some(ctx) = ctx else {
        return text.to_owned() + if trailing { " " } else { "" };
    };
    let before = ctx.get("before").and_then(Value::as_str).unwrap_or("");
    let after = ctx.get("after").and_then(Value::as_str).unwrap_or("");
    let mut text = if starts_sentence(before) {
        capitalize(text, keep)
    } else {
        lowercase_first_word(text, keep, ordinary)
    };
    let rest = after.trim_start_matches([' ', '\t']);
    if let Some(c) = rest.chars().next().filter(|c| *c != '\n') {
        let continues = ",.;:!?)]}\"'”’%…".contains(c) || c.is_lowercase() || digit(c);
        if continues && (!text.ends_with('?') || ".,;:!?".contains(c)) {
            text.truncate(text.trim_end_matches(['.', '!', '?', ',', ';', ':']).len());
        }
    }
    if before
        .chars()
        .last()
        .is_some_and(|c| !"([{\"'“‘/-–—\n\t ".contains(c))
    {
        text.insert(0, ' ');
    }
    match after.chars().next() {
        None if trailing => text.push(' '),
        Some(c) if !" \t\n".contains(c) && !",.;:!?)]}\"'”’%…".contains(c) => text.push(' '),
        _ => {}
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn baseline_context_examples() {
        let ordinary = [
            "quick", "some", "most", "or", "from", "that", "the", "google", "parakeet", "hello",
        ]
        .map(str::to_owned);
        for (text, before, after, expected) in [
            (
                "Some words.",
                "if I mess up and have to change ",
                " by hand.",
                "some words",
            ),
            (
                "Most recent.",
                "doesn't have memory of the ",
                " sentence.",
                "most recent",
            ),
            (
                "Or dictation.",
                "the most recent sentence",
                "",
                " or dictation. ",
            ),
            ("From Herro.", "then use the dictation", ".", " from Herro"),
            ("the next part.", "First sentence.", "", " The next part. "),
            ("the next part.", "First sentence. ", "", "The next part. "),
            (
                "Claude Code is great.",
                "I think ",
                " and fast",
                "Claude Code is great",
            ),
            ("API keys.", "store the ", " safely", "API keys"),
            ("I think so.", "well, ", " anyway", "I think so"),
            ("That works.", "Done. ", " Next item.", "That works."),
            ("hello there.", "", "", "Hello there. "),
            ("hello there.", "Line one\n", "", "Hello there. "),
            ("For example.", "(", ")", "for example"),
            ("Are you sure?", "She asked \"", "\"", "are you sure?"),
            ("Quick.", "a ", "fox", "quick "),
        ] {
            assert_eq!(
                fit(
                    text,
                    Some(&json!({"before":before,"after":after})),
                    true,
                    &[],
                    &ordinary
                ),
                expected
            );
        }
    }

    #[test]
    fn fitting_preserves_dictionary_and_interface_options() {
        assert_eq!(fit("Hello there.", None, false, &[], &[]), "Hello there.");
        assert_eq!(
            fit(
                "A quick fix.",
                Some(&json!({"before":"we need ","after":" here"})),
                true,
                &[],
                &[]
            ),
            "a quick fix"
        );
        assert_eq!(
            fit(
                "Parakeet runs locally.",
                Some(&json!({"before":"and ","after":" on the GPU"})),
                true,
                &["Parakeet".into()],
                &["parakeet".into()]
            ),
            "Parakeet runs locally"
        );
        assert_eq!(
            fit(
                "iPhone is ready.",
                Some(&json!({"before":"Done. "})),
                true,
                &["iPhone".into()],
                &[]
            ),
            "iPhone is ready. "
        );
        for before in ["- ", "First\n  * ", "• "] {
            assert_eq!(
                fit(
                    "check the logs.",
                    Some(&json!({"before":before})),
                    true,
                    &[],
                    &[]
                ),
                "Check the logs. "
            );
        }
        assert_eq!(
            fit("\u{1c}Some words.\u{1f}", None, false, &[], &[]),
            "Some words."
        );
    }
}
