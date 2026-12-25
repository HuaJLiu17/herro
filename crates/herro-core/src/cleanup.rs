//! Deterministic transcript cleanup, preserving the legacy rule order.
//!
//! The word guards deliberately use Unicode general categories L/N plus `_`:
//! Python's `re` word class excludes combining marks, unlike Rust regex's `\w`.

use regex::{Captures, Regex};
use serde_json::Value;
use std::collections::HashSet;
use std::sync::LazyLock;

const STRIP: &str = "\"'“”‘’(),.!?;:…-";
const FILLER: &str = "(?:u+m+|u+h+m*|e+r+m+|h+m+)";
const STUTTER_WORDS: &str = "a an the to in on of for at by with from into onto about and or but if then just like not i you we they he she it my our your their his its this these those what where when why how who which could would should will shall may might must am are was were be been has have i'm i'll i'd i've we're we'll we've you're they're it's that's there's don't doesn't didn't won't can't";

static WORD: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[\p{L}\p{N}_]$").expect("static word regex"));
static DECIMAL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\p{Nd}$").expect("static digit regex"));
static IGNORABLE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\p{Case_Ignorable}$").expect("static case regex"));
static BETWEEN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(
        r"(?i),[\s\x1c-\x1f]*(?P<f>{FILLER})[\s\x1c-\x1f]*,"
    ))
    .expect("static filler regex")
});
static LEADING: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(
        r"(?i)(^|[.!?][\s\x1c-\x1f]+)(?P<f>{FILLER})[,.]?[\s\x1c-\x1f]*"
    ))
    .expect("static filler regex")
});
static TRAILING: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(r"(?i),?[\s\x1c-\x1f]*(?P<f>{FILLER})")).expect("static filler regex")
});
static ANY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(r"(?i)[\s\x1c-\x1f]*(?P<f>{FILLER}),?")).expect("static filler regex")
});
static SPACE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[\s\x1c-\x1f]+").expect("static space regex"));
static BEFORE_PUNCT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[\s\x1c-\x1f]+([,.!?;:])").expect("static punctuation regex"));
static COMMA: LazyLock<Regex> = LazyLock::new(|| Regex::new(r",{2,}").expect("static comma regex"));
static PILE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"([.!?])[ \t]*[.!?,;:]+").expect("static pile regex"));
static PILE_BEFORE_END: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[,;:][ \t]*([.!?])").expect("static pile regex"));
static INITIAL_PUNCT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[,;:][\s\x1c-\x1f]*").expect("static punctuation regex"));
static SENTENCE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(^|[.!?][\s\x1c-\x1f]+)([a-z][^\s\x1c-\x1f]*)").expect("static sentence regex")
});
static ALIAS_SEPARATOR: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[\s\x1c-\x1f-]+").expect("static alias separator regex"));

fn py_space(c: char) -> bool {
    c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c)
}
fn py_word(c: char) -> bool {
    WORD.is_match(c.encode_utf8(&mut [0; 4]))
}
fn py_digit(c: char) -> bool {
    DECIMAL.is_match(c.encode_utf8(&mut [0; 4]))
        || matches!(c as u32,
        0xb2 | 0xb3 | 0xb9 | 0x1369..=0x1371 | 0x19da | 0x2070 | 0x2074..=0x2079 |
        0x2080..=0x2089 | 0x2460..=0x2468 | 0x2474..=0x247c | 0x2488..=0x2490 |
        0x24ea | 0x24f5..=0x24fd | 0x24ff | 0x2776..=0x277e | 0x2780..=0x2788 |
        0x278a..=0x2792 | 0x10a40..=0x10a43 | 0x10e60..=0x10e68 |
        0x11052..=0x1105a | 0x1f100..=0x1f10a)
}

/// Full-string lowercase includes Greek final-sigma context, as Python does.
pub fn python_lower(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let cased = |c: char| c.to_lowercase().to_string() != c.to_uppercase().to_string();
    let ignorable = |c: char| IGNORABLE.is_match(c.encode_utf8(&mut [0; 4]));
    let mut out = String::with_capacity(text.len());
    for (i, &c) in chars.iter().enumerate() {
        if c == 'Σ' {
            let before = chars[..i].iter().rev().copied().find(|&c| !ignorable(c));
            let after = chars[i + 1..].iter().copied().find(|&c| !ignorable(c));
            if before.is_some_and(cased) && !after.is_some_and(cased) {
                out.push('ς');
                continue;
            }
        }
        out.extend(c.to_lowercase());
    }
    out
}

fn boundary(text: &str, start: usize, end: usize, hyphen: bool) -> bool {
    let blocked = |c| py_word(c) || (hyphen && c == '-');
    !text[..start].chars().next_back().is_some_and(blocked)
        && !text[end..].chars().next().is_some_and(blocked)
}

fn filler_replace(text: &str, re: &Regex, leading: bool, trailing: bool) -> String {
    re.replace_all(text, |caps: &Captures<'_>| {
        let whole = caps.get(0).expect("whole static-regex capture");
        let f = caps.name("f").expect("filler static-regex capture");
        let is_trailing = !trailing
            || text[f.end()..]
                .chars()
                .next()
                .is_none_or(|c| ".!?".contains(c));
        if boundary(text, f.start(), f.end(), true) && is_trailing {
            if leading {
                caps.get(1).map_or("", |m| m.as_str()).to_owned()
            } else {
                String::new()
            }
        } else {
            whole.as_str().to_owned()
        }
    })
    .into_owned()
}

pub fn remove_fillers(text: &str) -> String {
    let text = filler_replace(text, &BETWEEN, false, false);
    let text = filler_replace(&text, &LEADING, true, false);
    let text = filler_replace(&text, &TRAILING, false, true);
    filler_replace(&text, &ANY, false, false)
}

fn tokens(text: &str) -> Vec<String> {
    text.split(py_space)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect()
}
fn key(token: &str) -> String {
    python_lower(token.trim_matches(|c| STRIP.contains(c)))
}
fn punctuated(token: &str) -> bool {
    token
        .trim_end_matches(py_space)
        .chars()
        .next_back()
        .is_some_and(|c| STRIP.contains(c))
}
fn tail(token: &str) -> &str {
    &token[token.trim_end_matches(|c| STRIP.contains(c)).len()..]
}

pub fn collapse_repeats(text: &str, speech: Option<f64>) -> String {
    let mut tokens = tokens(text);
    if tokens.len() < 3 || speech.is_none_or(|s| s == 0.0 || tokens.len() as f64 / s <= 4.5) {
        return text.to_owned();
    }
    let mut keys: Vec<String> = tokens.iter().map(|s| key(s)).collect();
    for size in (1..=4).rev() {
        let mut i = 0;
        while i + size * 3 <= tokens.len() {
            let phrase = keys[i..i + size].to_vec();
            if phrase
                .iter()
                .any(|s| s.is_empty() || s.chars().any(py_digit))
            {
                i += 1;
                continue;
            }
            let mut repeats = 1;
            while i + (repeats + 1) * size <= keys.len()
                && keys[i + repeats * size..i + (repeats + 1) * size] == phrase
            {
                repeats += 1;
            }
            let punct = (0..repeats.saturating_sub(1))
                .all(|k| punctuated(&tokens[i + k * size + size - 1]));
            if repeats >= 3 && punct {
                let ending = tail(&tokens[i + repeats * size - 1]).to_owned();
                let mut kept = tokens[i..i + size].to_vec();
                kept[size - 1] = format!(
                    "{}{}",
                    kept[size - 1].trim_end_matches(|c| STRIP.contains(c)),
                    ending
                );
                tokens.splice(i..i + repeats * size, kept);
                keys.splice(i..i + repeats * size, phrase);
                i += size;
            } else {
                i += 1;
            }
        }
    }
    tokens.join(" ")
}

pub fn collapse_stutters(text: &str) -> String {
    let mut tokens = tokens(text);
    if tokens.len() < 2 {
        return text.to_owned();
    }
    let mut keys: Vec<String> = tokens.iter().map(|s| key(s)).collect();
    let words: HashSet<&str> = STUTTER_WORDS.split_whitespace().collect();
    let phrase_extra = [
        "is", "can", "do", "me", "us", "him", "them", "her", "there", "here",
    ];
    let mut i = 0;
    while i + 4 <= tokens.len() {
        let phrase = keys[i..i + 2].to_vec();
        if phrase.iter().all(|s| !s.is_empty())
            && phrase[0] != phrase[1]
            && phrase
                .iter()
                .any(|s| words.contains(s.as_str()) || phrase_extra.contains(&s.as_str()))
            && !phrase.iter().any(|s| s.chars().any(py_digit))
        {
            let mut repeats = 1;
            while i + (repeats + 1) * 2 <= tokens.len()
                && keys[i + repeats * 2..i + (repeats + 1) * 2] == phrase
                && (0..2).all(|k| !punctuated(&tokens[i + (repeats - 1) * 2 + k]))
            {
                repeats += 1;
            }
            if repeats >= 2 {
                let ending = tail(&tokens[i + repeats * 2 - 1]).to_owned();
                let mut kept = tokens[i..i + 2].to_vec();
                kept[1] = format!(
                    "{}{}",
                    kept[1].trim_end_matches(|c| STRIP.contains(c)),
                    ending
                );
                tokens.splice(i..i + repeats * 2, kept);
                keys.splice(i..i + repeats * 2, phrase);
                continue;
            }
        }
        i += 1;
    }
    i = 0;
    while i + 2 <= tokens.len() {
        let word = keys[i].clone();
        if words.contains(word.as_str()) {
            let mut repeats = 1;
            while i + repeats < tokens.len()
                && keys[i + repeats] == word
                && !punctuated(&tokens[i + repeats - 1])
            {
                repeats += 1;
            }
            if repeats >= 2 {
                let ending = tail(&tokens[i + repeats - 1]).to_owned();
                let kept = format!(
                    "{}{}",
                    tokens[i].trim_end_matches(|c| STRIP.contains(c)),
                    ending
                );
                tokens.splice(i..i + repeats, [kept]);
                keys.splice(i..i + repeats, [word]);
                continue;
            }
        }
        i += 1;
    }
    tokens.join(" ")
}

fn entry_words(entries: &Value) -> impl Iterator<Item = &Value> {
    entries.as_array().into_iter().flatten()
}

pub fn correct_dictionary(text: &str, entries: &Value) -> String {
    // Vec preserves Python dict insertion order and stable ties between forms.
    let mut mapping: Vec<(String, String)> = Vec::new();
    for entry in entry_words(entries) {
        let word = entry["word"].as_str().unwrap_or("");
        let aliases = entry["sounds_like"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str);
        for form in aliases.chain(std::iter::once(word)) {
            let norm = ALIAS_SEPARATOR
                .replace_all(&python_lower(form), " ")
                .trim_matches(py_space)
                .to_owned();
            if !mapping.iter().any(|(key, _)| *key == norm) {
                mapping.push((norm, word.to_owned()));
            }
        }
    }
    if mapping.is_empty() {
        return text.to_owned();
    }
    let mut forms: Vec<&str> = mapping.iter().map(|(form, _)| form.as_str()).collect();
    forms.sort_by_key(|form| std::cmp::Reverse(form.chars().count()));
    let alternatives: Vec<String> = forms
        .iter()
        .map(|form| {
            form.split(py_space)
                .filter(|s| !s.is_empty())
                .map(regex::escape)
                .collect::<Vec<_>>()
                .join(r"[\s\x1c-\x1f-]+")
        })
        .collect();
    let pattern = format!("(?i:{})", alternatives.join("|"));
    let Ok(re) = Regex::new(&pattern) else {
        return text.to_owned();
    };
    let mut out = String::with_capacity(text.len());
    let mut copied = 0;
    let mut search = 0;
    while search <= text.len() {
        let Some(m) = re.find_at(text, search) else {
            break;
        };
        if boundary(text, m.start(), m.end(), false) {
            out.push_str(&text[copied..m.start()]);
            let lowered = python_lower(m.as_str());
            let norm = ALIAS_SEPARATOR.replace_all(&lowered, " ");
            let replacement = mapping.iter().find(|(key, _)| *key == norm);
            out.push_str(replacement.map_or(m.as_str(), |(_, value)| value.as_str()));
            copied = m.end();
            if m.end() > m.start() {
                search = m.end();
                continue;
            }
        }
        // A rejected word guard must advance from the match's start, not end:
        // another alias can begin within the rejected phrase, as in Python's
        // lookaround-based expression. Also advance safely after empty aliases.
        if let Some(c) = text[m.start()..].chars().next() {
            search = m.start() + c.len_utf8();
        } else {
            break;
        }
    }
    out.push_str(&text[copied..]);
    out
}

fn keep_lower_words(entries: &Value) -> HashSet<String> {
    entry_words(entries)
        .filter_map(|entry| entry["word"].as_str())
        .filter_map(|word| word.split(py_space).find(|s| !s.is_empty()))
        .filter(|first| {
            first.chars().next().is_some_and(char::is_lowercase)
                && !(first.chars().all(char::is_alphabetic)
                    && !first.chars().any(char::is_uppercase))
        })
        .map(str::to_owned)
        .collect()
}

pub fn tidy(text: &str, keep_lower: Option<&HashSet<String>>) -> String {
    let mut text = SPACE
        .replace_all(text, " ")
        .trim_matches(py_space)
        .to_owned();
    text = BEFORE_PUNCT.replace_all(&text, "$1").into_owned();
    // Zero-width lookahead implemented directly so adjacent punctuation is not skipped.
    let mut spaced = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        spaced.push(c);
        if ",;:".contains(c)
            && chars.peek().is_some_and(|&next| {
                !py_space(next) && !DECIMAL.is_match(next.encode_utf8(&mut [0; 4]))
            })
        {
            spaced.push(' ');
        }
    }
    text = COMMA.replace_all(&spaced, ",").into_owned();
    text = PILE.replace_all(&text, "$1").into_owned();
    text = PILE_BEFORE_END.replace_all(&text, "$1").into_owned();
    text = INITIAL_PUNCT.replace_all(&text, "").into_owned();
    SENTENCE
        .replace_all(&text, |caps: &Captures<'_>| {
            let prefix = caps.get(1).map_or("", |m| m.as_str());
            let word = caps.get(2).map_or("", |m| m.as_str());
            if keep_lower
                .is_some_and(|keep| keep.contains(word.trim_end_matches(|c| STRIP.contains(c))))
            {
                return format!("{prefix}{word}");
            }
            let mut chars = word.chars();
            match chars.next() {
                Some(first) => format!(
                    "{prefix}{}{rest}",
                    first.to_uppercase(),
                    rest = chars.as_str()
                ),
                None => prefix.to_owned(),
            }
        })
        .into_owned()
}

/// Cleanup in legacy order: fillers, loops, stutters, aliases, then punctuation.
pub fn clean(
    text: &str,
    entries: &Value,
    remove_filler_words: bool,
    speech: Option<f64>,
) -> String {
    let text = if remove_filler_words {
        remove_fillers(text)
    } else {
        text.to_owned()
    };
    let text = collapse_repeats(&text, speech);
    let text = collapse_stutters(&text);
    let text = correct_dictionary(&text, entries);
    tidy(&text, Some(&keep_lower_words(entries)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn d() -> Value {
        json!([{"id":1,"word":"Herro","sounds_like":["harrow","herrow"]},{"id":2,"word":"Claude Code","sounds_like":["cloud code","claw code"]},{"id":3,"word":"API","sounds_like":[]}])
    }
    #[test]
    fn fillers_and_boundaries() {
        for (input, expected) in [
            ("Um, so I think this works.", "So I think this works."),
            ("I, uh, think it works.", "I think it works."),
            ("It works, uh.", "It works."),
            (
                "We should umm ship it. Uh, tomorrow.",
                "We should ship it. Tomorrow.",
            ),
            (
                "Umbrella and humming are words.",
                "Umbrella and humming are words.",
            ),
            ("Um, uh, okay.", "Okay."),
            ("Mm-hmm.", "Mm-hmm."),
            ("Mm-hmm, that works.", "Mm-hmm, that works."),
            ("Uh-huh, I see.", "Uh-huh, I see."),
        ] {
            assert_eq!(clean(input, &json!([]), true, None), expected, "{input}");
        }
        assert_eq!(clean("Um, so yes.", &json!([]), false, None), "Um, so yes.");
    }
    #[test]
    fn dictionary_parity() {
        for (input, expected) in [
            ("This is a test of Harrow.", "This is a test of Herro."),
            ("harrow's hotkey works", "Herro's hotkey works"),
            (
                "I use cloud  code daily and claw-code too.",
                "I use Claude Code daily and Claude Code too.",
            ),
            ("the api is fine", "The API is fine"),
            ("Harrowing news", "Harrowing news"),
        ] {
            assert_eq!(clean(input, &d(), true, None), expected);
        }
        let entries = json!([{"word":"GPT-4","sounds_like":["gpt four","gpt-four"]}]);
        assert_eq!(
            clean("I used gpt-four today.", &entries, true, None),
            "I used GPT-4 today."
        );
        assert_eq!(
            clean("I used gpt four today.", &entries, true, None),
            "I used GPT-4 today."
        );
    }
    #[test]
    fn tidy_parity() {
        assert_eq!(tidy("hello , world .", None), "Hello, world.");
        assert_eq!(tidy("one.two", None), "One.two");
        assert_eq!(
            tidy("price is 1,000 dollars", None),
            "Price is 1,000 dollars"
        );
    }
    #[test]
    fn model_loops_and_real_repetitions() {
        for (input, seconds, expected) in [
            ("Jeff, Jeff, Jeff, Jeff.", 0.6, "Jeff."),
            ("Hello, hello, hello.", 0.5, "Hello."),
            (
                "What is that? What is that? What is that?",
                1.0,
                "What is that?",
            ),
            (
                "No, no, no, that is wrong.",
                2.0,
                "No, no, no, that is wrong.",
            ),
            (
                "Okay, okay, okay, I will do it.",
                2.2,
                "Okay, okay, okay, I will do it.",
            ),
            (
                "Wait, wait, wait, listen.",
                1.8,
                "Wait, wait, wait, listen.",
            ),
            ("My code is 7, 7, 7, 2.", 0.8, "My code is 7, 7, 7, 2."),
            ("Yeah, yeah.", 0.4, "Yeah, yeah."),
            ("I said go go go now.", 0.5, "I said go go go now."),
            ("", 1.0, ""),
        ] {
            assert_eq!(collapse_repeats(input, Some(seconds)), expected);
        }
        assert_eq!(
            collapse_repeats("Jeff, Jeff, Jeff, Jeff.", None),
            "Jeff, Jeff, Jeff, Jeff."
        );
        assert_eq!(
            clean("Harrow, harrow, harrow.", &d(), true, Some(0.6)),
            "Herro."
        );
        assert_eq!(
            clean("Harrow, harrow, harrow.", &d(), true, Some(3.0)),
            "Herro, Herro, Herro."
        );
    }
    #[test]
    fn punctuation_dictionary() {
        let entries = json!([{"word":".","sounds_like":["dot","ta"]}]);
        for (input, expected) in [
            ("Ta ta ta.", "."),
            ("That is a lot, ta.", "That is a lot."),
            ("Put a dot there.", "Put a. There."),
        ] {
            assert_eq!(clean(input, &entries, true, None), expected);
        }
    }
    #[test]
    fn stutters_preserve_valid_doubling() {
        for (input, expected) in [
            (
                "And then and then write up the plan.",
                "And then write up the plan.",
            ),
            ("Give me give me a second.", "Give me a second."),
            ("Like, uh, like this.", "Like this."),
            ("In in the folder.", "In the folder."),
            ("What what is that?", "What is that?"),
        ] {
            assert_eq!(clean(input, &json!([]), true, None), expected);
        }
        for input in [
            "I know that that works.",
            "I had had enough.",
            "Give her her book.",
            "Twenty twenty seven.",
            "Blah blah blah.",
            "F F M P E G.",
            "Yeah, yeah.",
            "I said go go go now.",
        ] {
            assert_eq!(clean(input, &json!([]), true, None), input);
        }
    }
    #[test]
    fn mixed_case_preferred_words() {
        let entries = json!([{"word":"iPhone","sounds_like":["eye phone"]},{"word":"onnx-asr","sounds_like":["onnx asr"]},{"word":"would","sounds_like":["wood"]}]);
        for (input, expected) in [
            (
                "eye phone is ready. eye phone works.",
                "iPhone is ready. iPhone works.",
            ),
            ("onnx asr runs fast.", "onnx-asr runs fast."),
            ("wood that work?", "Would that work?"),
        ] {
            assert_eq!(clean(input, &entries, true, None), expected);
        }
    }
    #[test]
    fn unicode_and_first_alias_precedence() {
        let entries = json!([{"word":"First","sounds_like":["word"]},{"word":"Second","sounds_like":["word"]}]);
        assert_eq!(
            clean("word Word wordy", &entries, true, None),
            "First First wordy"
        );
        assert_eq!(python_lower("ΟΣ ΟΣΑ ΟΣ'"), "ος οσα ος'");
        assert_eq!(collapse_repeats("², ², ².", Some(0.1)), "², ², ².");
        assert_eq!(clean("um\u{1c}test", &json!([]), true, None), "Test");
    }
}
