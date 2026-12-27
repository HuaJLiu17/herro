//! Settle names from the dictionary with a second opinion.
//!
//! The main speech model writes better sentences but does not know the user's
//! names. A second model can be told them. Its text is only trusted for those
//! names, and only where the main model heard something that sounds close.

use crate::context::casefold;
use crate::learning::{matching_blocks, similarity};
use std::ops::Range;

/// Below this, two spellings are different words and not two tries at one.
const CLOSE: f64 = 0.62;
/// One extra or missing letter in a word of five. "Hero" and "Herro" are.
const NEARLY_SAME: f64 = 0.88;

struct Token {
    range: Range<usize>,
    norm: String,
}

/// Words without the punctuation around them and without a possessive ending.
fn tokens(text: &str) -> Vec<Token> {
    let mut found = Vec::new();
    let mut start = 0;
    for part in text.split_inclusive(char::is_whitespace) {
        let core = part.trim_matches(|c: char| !c.is_alphanumeric());
        let from = start + part.find(core).unwrap_or(0);
        start += part.len();
        let core = ["'s", "’s"]
            .iter()
            .find_map(|end| core.strip_suffix(end))
            .unwrap_or(core);
        if !core.is_empty() {
            found.push(Token {
                range: from..from + core.len(),
                norm: casefold(core),
            });
        }
    }
    found
}

struct Name<'a> {
    word: &'a str,
    parts: Vec<String>,
    letters: String,
}

fn names(words: &[String]) -> Vec<Name<'_>> {
    words
        .iter()
        .map(|word| {
            let parts: Vec<String> = tokens(word).into_iter().map(|token| token.norm).collect();
            Name {
                word,
                letters: parts.concat(),
                parts,
            }
        })
        // Two letters are close to far too many ordinary words.
        .filter(|name| name.letters.chars().count() >= 3)
        .collect()
}

fn joined(tokens: &[Token]) -> String {
    tokens.iter().map(|token| token.norm.as_str()).collect()
}

/// Which words already belong to a name, spelled as one.
fn settled(tokens: &[Token], names: &[Name]) -> Vec<bool> {
    let mut done = vec![false; tokens.len()];
    for name in names {
        let size = name.parts.len();
        for at in 0..(tokens.len() + 1).saturating_sub(size) {
            let window = &tokens[at..at + size];
            if name.parts.iter().eq(window.iter().map(|token| &token.norm)) {
                done[at..at + size].fill(true);
            }
        }
    }
    done
}

/// True when something in `text` sounds like a name but is not written as one.
pub fn sounds_close(text: &str, words: &[String]) -> bool {
    let heard = tokens(text);
    let names = names(words);
    let done = settled(&heard, &names);
    names.iter().any(|name| {
        (1..=name.parts.len() + 1).any(|size| {
            heard
                .windows(size)
                .zip(done.windows(size))
                .any(|(window, done)| {
                    !done.contains(&true) && similarity(&joined(window), &name.letters) >= CLOSE
                })
        })
    })
}

/// Take the names in `hinted` over into `heard`, one sentence, and nothing else.
pub fn settle(heard: &str, hinted: &str, words: &[String]) -> String {
    let names = names(words);
    let (ours, theirs) = (tokens(heard), tokens(hinted));
    let done = settled(&ours, &names);
    let list = |tokens: &[Token]| -> Vec<String> {
        tokens.iter().map(|token| token.norm.clone()).collect()
    };
    let mut changes: Vec<(Range<usize>, &str)> = Vec::new();
    let (mut i, mut j) = (0, 0);
    for block in matching_blocks(&list(&ours), &list(&theirs), false) {
        let (end_i, end_j) = (block.a, block.b);
        if i < end_i && j < end_j {
            for name in &names {
                let size = name.parts.len();
                for at in (j + 1).saturating_sub(size)..end_j {
                    let Some(window) = theirs.get(at..at + size) else {
                        break;
                    };
                    if !name.parts.iter().eq(window.iter().map(|token| &token.norm)) {
                        continue;
                    }
                    // A name can reach into words that both models agree on.
                    let from = i.saturating_sub(j.saturating_sub(at));
                    let to = (end_i + (at + size).saturating_sub(end_j)).min(ours.len());
                    let best = (from..to)
                        .flat_map(|a| (a + 1..=to.min(a + size + 2)).map(move |b| a..b))
                        .filter(|range| !done[range.clone()].contains(&true))
                        .map(|range| {
                            (
                                similarity(&joined(&ours[range.clone()]), &name.letters),
                                range,
                            )
                        })
                        .filter(|(score, _)| *score >= CLOSE)
                        .max_by(|a, b| a.0.total_cmp(&b.0).then(b.1.len().cmp(&a.1.len())));
                    if let Some((_, range)) = best {
                        let span = ours[range.start].range.start..ours[range.end - 1].range.end;
                        changes.push((span, name.word));
                    }
                }
            }
        }
        i = block.a + block.size;
        j = block.b + block.size;
    }
    // A capital inside a sentence means that the main model heard a name too.
    for (token, done) in ours.iter().zip(&done).skip(1) {
        let word = &heard[token.range.clone()];
        if !done
            && word.starts_with(char::is_uppercase)
            && word.chars().any(char::is_lowercase)
            && let Some(name) = names.iter().find(|name| {
                name.parts.len() == 1 && similarity(&token.norm, &name.letters) >= NEARLY_SAME
            })
        {
            changes.push((token.range.clone(), name.word));
        }
    }
    // The longer name wins where two of them claim the same words.
    changes.sort_by_key(|(span, _)| (span.start, std::cmp::Reverse(span.end)));
    let mut out = String::with_capacity(heard.len());
    let mut copied = 0;
    for (span, word) in changes {
        if span.start >= copied {
            out.push_str(&heard[copied..span.start]);
            out.push_str(word);
            copied = span.end;
        }
    }
    out + &heard[copied..]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words() -> Vec<String> {
        [
            "Herro",
            "Claude Code",
            "Claude",
            "Wispr Flow",
            "Jev",
            "TypeSafe",
            "Lewis",
        ]
        .map(str::to_owned)
        .to_vec()
    }

    /// Every pair is what the two models of this Mac wrote for one sentence.
    #[test]
    fn only_names_are_taken_from_the_second_model() {
        for (heard, hinted, expected) in [
            (
                "I think the dictionary is broken in the hero app.",
                "I think the dictionary is broken in the Herro app",
                "I think the dictionary is broken in the Herro app.",
            ),
            (
                "Pero is not typing into my text box.",
                "Herro is not typing into my text box",
                "Herro is not typing into my text box.",
            ),
            (
                "We use type safe for the back end.",
                "We use TypeSafe for the backend",
                "We use TypeSafe for the back end.",
            ),
            (
                "We need a hero shot of the Diamond City.",
                "We need a hero shot of the diamond city",
                "We need a hero shot of the Diamond City.",
            ),
            (
                "Send it to Jev and Lewis before lunch.",
                "Send it to Jevan Lewis before lunch",
                "Send it to Jev and Lewis before lunch.",
            ),
            (
                "He uses whisker flow, and hero's menu.",
                "he uses Wispr Flow and Herro's menu",
                "He uses Wispr Flow, and Herro's menu.",
            ),
            (
                "Lord, code pushed it.",
                "Claude Code pushed it",
                "Claude Code pushed it.",
            ),
            // A name the main model heard nothing like is not believed.
            (
                "Open the window now.",
                "Open Herro now",
                "Open the window now.",
            ),
            (
                "I want Hero to open first.",
                "I want hero to open first",
                "I want Herro to open first.",
            ),
            ("Hero of the day.", "hero of the day", "Hero of the day."),
            ("", "Herro", ""),
            ("Open hero.", "", "Open hero."),
        ] {
            assert_eq!(settle(heard, hinted, &words()), expected);
        }
    }

    #[test]
    fn the_second_model_is_asked_only_when_a_name_may_be_there() {
        for text in ["Open hero now.", "Use type safe here.", "whisker flow"] {
            assert!(sounds_close(text, &words()), "{text}");
        }
        for text in [
            "",
            "Please move the meeting to Monday.",
            "Open Herro now.",
            "Ask Claude Code and Lewis.",
        ] {
            assert!(!sounds_close(text, &words()), "{text}");
        }
        assert!(!sounds_close("Open hero now.", &[]));
        assert!(!sounds_close("I am at an inn.", &["AI".into()]));
    }
}
