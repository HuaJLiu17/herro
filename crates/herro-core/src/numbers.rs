//! Bounded English cardinal and decimal formatting for Standard dictation.
//!
//! This is a grammar, not a general language interpretation step. Ambiguous
//! clock/date/code spans and unsupported number sequences remain unchanged.

use regex::Regex;
use std::sync::LazyLock;

const MAX_INTEGER: u64 = 999_999_999_999;
const MAX_TOKENS: usize = 48;
const MAX_DECIMALS: usize = 18;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Atom {
    Number(u64),
    Hundred,
    Scale(u64),
    Grand,
    And,
    Article,
    Couple,
    Of,
    Decimal,
    Negative,
    Oh,
}

#[derive(Debug)]
struct Token<'a> {
    start: usize,
    end: usize,
    raw: &'a str,
    lower: String,
    atom: Option<Atom>,
}

fn atom(word: &str) -> Option<Atom> {
    let direct = match word {
        "zero" => Atom::Number(0),
        "one" => Atom::Number(1),
        "two" => Atom::Number(2),
        "three" => Atom::Number(3),
        "four" => Atom::Number(4),
        "five" => Atom::Number(5),
        "six" => Atom::Number(6),
        "seven" => Atom::Number(7),
        "eight" => Atom::Number(8),
        "nine" => Atom::Number(9),
        "ten" => Atom::Number(10),
        "eleven" => Atom::Number(11),
        "twelve" => Atom::Number(12),
        "thirteen" => Atom::Number(13),
        "fourteen" => Atom::Number(14),
        "fifteen" => Atom::Number(15),
        "sixteen" => Atom::Number(16),
        "seventeen" => Atom::Number(17),
        "eighteen" => Atom::Number(18),
        "nineteen" => Atom::Number(19),
        "twenty" => Atom::Number(20),
        "thirty" => Atom::Number(30),
        "forty" => Atom::Number(40),
        "fifty" => Atom::Number(50),
        "sixty" => Atom::Number(60),
        "seventy" => Atom::Number(70),
        "eighty" => Atom::Number(80),
        "ninety" => Atom::Number(90),
        "hundred" => Atom::Hundred,
        "thousand" => Atom::Scale(1_000),
        "million" => Atom::Scale(1_000_000),
        "billion" => Atom::Scale(1_000_000_000),
        "grand" => Atom::Grand,
        "and" => Atom::And,
        "a" | "an" => Atom::Article,
        "couple" => Atom::Couple,
        "of" => Atom::Of,
        "point" | "dot" => Atom::Decimal,
        "negative" | "minus" => Atom::Negative,
        "oh" => Atom::Oh,
        _ => {
            if word.bytes().all(|ch| ch.is_ascii_digit()) && !word.is_empty() {
                return word.parse::<u64>().ok().map(Atom::Number);
            }
            // ASR sometimes emits unhyphenated compounds such as twentyfive.
            for (prefix, tens) in [
                ("twenty", 20),
                ("thirty", 30),
                ("forty", 40),
                ("fifty", 50),
                ("sixty", 60),
                ("seventy", 70),
                ("eighty", 80),
                ("ninety", 90),
            ] {
                if let Some(suffix) = word.strip_prefix(prefix)
                    && let Some(Atom::Number(unit @ 1..=9)) = atom(suffix)
                {
                    return Some(Atom::Number(tens + unit));
                }
            }
            return None;
        }
    };
    Some(direct)
}

fn gap_is_joinable(gap: &str) -> bool {
    gap.chars()
        .all(|ch| matches!(ch, ' ' | '\t' | '-' | '\u{2010}' | '\u{2011}'))
        && !gap.is_empty()
        // A hyphen with surrounding whitespace is an operator separator,
        // rather than the hyphen in a compound such as twenty-five.
        && !(gap.contains('-') && gap.chars().any(char::is_whitespace))
}

fn plain_number(atoms: &[Atom]) -> Option<u64> {
    match atoms {
        [Atom::Number(number)] => Some(*number),
        [Atom::Number(tens), Atom::Number(unit)]
            if (20..=90).contains(tens) && tens % 10 == 0 && (1..=9).contains(unit) =>
        {
            tens.checked_add(*unit)
        }
        _ => None,
    }
}

fn coefficient(atoms: &[Atom]) -> Option<u64> {
    match atoms {
        [] | [Atom::Article] => Some(1),
        [Atom::Couple]
        | [Atom::Article, Atom::Couple]
        | [Atom::Couple, Atom::Of]
        | [Atom::Article, Atom::Couple, Atom::Of] => Some(2),
        _ => plain_number(atoms),
    }
}

fn group(atoms: &[Atom]) -> Option<u64> {
    if let Some(index) = atoms.iter().position(|atom| *atom == Atom::Hundred) {
        let head = coefficient(&atoms[..index])?;
        if !(1..=99).contains(&head) {
            return None;
        }
        let mut tail = &atoms[index + 1..];
        if tail.first() == Some(&Atom::And) {
            tail = &tail[1..];
        }
        let tail = if tail.is_empty() {
            0
        } else {
            plain_number(tail)?
        };
        if tail >= 100 {
            return None;
        }
        return head.checked_mul(100)?.checked_add(tail);
    }
    if let Some(number) = plain_number(atoms) {
        return Some(number);
    }
    // US grouped hundreds / years: one twenty-five, nineteen ninety-nine,
    // twenty twenty-seven. Adjacent individual digits are deliberately not
    // concatenated, so an unlabelled spoken PIN is not guessed as a quantity.
    if let Some(Atom::Number(head @ 1..=99)) = atoms.first() {
        let tail = plain_number(&atoms[1..])?;
        if (10..=99).contains(&tail) {
            return head.checked_mul(100)?.checked_add(tail);
        }
    }
    None
}

fn integer(atoms: &[Atom]) -> Option<u64> {
    if atoms.is_empty() {
        return None;
    }
    let mut total = 0_u64;
    let mut start = 0;
    let mut previous_scale = u64::MAX;
    let mut saw_scale = false;
    for (index, atom) in atoms.iter().enumerate() {
        let scale = match atom {
            Atom::Scale(value) => *value,
            Atom::Grand => 1_000,
            _ => continue,
        };
        if scale >= previous_scale {
            return None;
        }
        let mut prefix = &atoms[start..index];
        if saw_scale && prefix.first() == Some(&Atom::And) {
            prefix = &prefix[1..];
        }
        let head = if prefix.is_empty() {
            if *atom == Atom::Grand {
                return None;
            }
            1
        } else if matches!(
            prefix,
            [Atom::Article]
                | [Atom::Couple]
                | [Atom::Article, Atom::Couple]
                | [Atom::Couple, Atom::Of]
                | [Atom::Article, Atom::Couple, Atom::Of]
        ) {
            coefficient(prefix)?
        } else {
            group(prefix)?
        };
        total = total.checked_add(head.checked_mul(scale)?)?;
        if total > MAX_INTEGER {
            return None;
        }
        previous_scale = scale;
        saw_scale = true;
        start = index + 1;
    }
    let mut tail = &atoms[start..];
    if saw_scale && tail.first() == Some(&Atom::And) {
        tail = &tail[1..];
    }
    if !tail.is_empty() {
        let value = group(tail)?;
        if saw_scale && value >= previous_scale {
            return None;
        }
        total = total.checked_add(value)?;
    } else if !saw_scale {
        return None;
    }
    (total <= MAX_INTEGER).then_some(total)
}

fn fraction(tokens: &[Token<'_>]) -> Option<String> {
    if tokens.is_empty() {
        return None;
    }
    let mut result = String::new();
    let mut index = 0;
    while index < tokens.len() {
        let token = &tokens[index];
        match token.atom? {
            Atom::Oh => result.push('0'),
            Atom::Number(tens) => {
                if token.raw.bytes().all(|ch| ch.is_ascii_digit()) {
                    result.push_str(token.raw);
                } else if (20..=90).contains(&tens)
                    && tens % 10 == 0
                    && let Some(Atom::Number(unit @ 1..=9)) =
                        tokens.get(index + 1).and_then(|next| next.atom)
                {
                    result.push_str(&(tens + unit).to_string());
                    index += 1;
                } else if tens < 100 {
                    result.push_str(&tens.to_string());
                } else {
                    return None;
                }
            }
            _ => return None,
        }
        if result.len() > MAX_DECIMALS {
            return None;
        }
        index += 1;
    }
    Some(result)
}

fn render(tokens: &[Token<'_>]) -> Option<String> {
    let negative = tokens.first()?.atom == Some(Atom::Negative);
    let tokens = if negative { &tokens[1..] } else { tokens };
    if tokens.is_empty() {
        return None;
    }
    let atoms: Vec<_> = tokens
        .iter()
        .map(|token| token.atom)
        .collect::<Option<_>>()?;
    let sign = if negative { "-" } else { "" };
    if let Some(index) = atoms.iter().position(|atom| *atom == Atom::Decimal) {
        if atoms[index + 1..].contains(&Atom::Decimal) {
            return None;
        }
        let whole = if index == 0 {
            0
        } else {
            integer(&atoms[..index])?
        };
        let right = &tokens[index + 1..];
        // Preserve a scale following a decimal as one phrase, rather than
        // accidentally converting it into an independent extra quantity.
        let (right, suffix) = if right
            .last()
            .is_some_and(|token| matches!(token.atom, Some(Atom::Scale(_) | Atom::Grand)))
        {
            (
                &right[..right.len() - 1],
                right.last().map(|token| token.raw),
            )
        } else {
            (right, None)
        };
        let digits = fraction(right)?;
        let suffix = suffix.map_or(String::new(), |word| format!(" {word}"));
        Some(format!("{sign}{whole}.{digits}{suffix}"))
    } else {
        Some(format!("{sign}{}", integer(&atoms)?))
    }
}

fn number_end(text: &str, tokens: &[Token<'_>], start: usize) -> usize {
    let mut end = start + 1;
    while end < tokens.len() && end - start < MAX_TOKENS {
        let next = &tokens[end];
        if next.atom.is_none() || !gap_is_joinable(&text[tokens[end - 1].end..next.start]) {
            break;
        }
        if matches!(next.atom, Some(Atom::Negative | Atom::Article)) {
            break;
        }
        if next.atom == Some(Atom::And)
            && !matches!(
                tokens[end - 1].atom,
                Some(Atom::Hundred | Atom::Scale(_) | Atom::Grand)
            )
        {
            break;
        }
        if next.atom == Some(Atom::Of) && tokens[end - 1].atom != Some(Atom::Couple) {
            break;
        }
        if next.atom == Some(Atom::Couple) && tokens[end - 1].atom != Some(Atom::Article) {
            break;
        }
        end += 1;
    }
    end
}

/// Recognize an existing decimal literal only to attach an explicit unit. The
/// ordinary digit-only path continues to leave punctuation and precision alone.
fn scalar(text: &str, tokens: &[Token<'_>], start: usize) -> (usize, Option<String>) {
    let mut end = number_end(text, tokens, start);
    let negative_word = tokens[start].atom == Some(Atom::Negative);
    let digit_start = start + usize::from(negative_word);
    if end == digit_start + 1
        && tokens
            .get(digit_start)
            .is_some_and(|token| token.raw.bytes().all(|ch| ch.is_ascii_digit()))
        && let Some(next) = tokens.get(end)
        && next.raw.bytes().all(|ch| ch.is_ascii_digit())
        && &text[tokens[digit_start].end..next.start] == "."
    {
        end += 1;
        let sign = if negative_word { "-" } else { "" };
        return (
            end,
            Some(format!(
                "{sign}{}",
                &text[tokens[digit_start].start..next.end]
            )),
        );
    }
    (end, render(&tokens[start..end]))
}

fn unsigned_integer(value: &str) -> Option<u64> {
    if value.is_empty() || !value.bytes().all(|ch| ch.is_ascii_digit()) {
        return None;
    }
    let value = value.parse::<u64>().ok()?;
    (value <= MAX_INTEGER).then_some(value)
}

fn money(value: &str, cents: Option<u64>) -> Option<String> {
    let (sign, value) = value
        .strip_prefix('-')
        .map_or(("", value), |value| ("-", value));
    if let Some(cents) = cents {
        if cents > 99 {
            return None;
        }
        return Some(format!("{sign}${}.{:02}", unsigned_integer(value)?, cents));
    }
    if let Some((whole, fraction)) = value.split_once('.') {
        let whole = unsigned_integer(whole)?;
        if fraction.is_empty() || !fraction.bytes().all(|ch| ch.is_ascii_digit()) {
            return None;
        }
        let fraction = if fraction.len() == 1 {
            format!("{fraction}0")
        } else {
            fraction.to_owned()
        };
        Some(format!("{sign}${whole}.{fraction}"))
    } else {
        Some(format!("{sign}${}", unsigned_integer(value)?))
    }
}

struct UnitFormat {
    end: usize,
    replacement: Option<String>,
}

fn has_gap(text: &str, tokens: &[Token<'_>], previous: usize, next: usize) -> bool {
    tokens
        .get(next)
        .is_some_and(|token| gap_is_joinable(&text[tokens[previous].end..token.start]))
}

fn named_denominator(word: &str) -> Option<u64> {
    Some(match word {
        "half" | "halves" => 2,
        "third" | "thirds" => 3,
        "fourth" | "fourths" | "quarter" | "quarters" => 4,
        "fifth" | "fifths" => 5,
        "sixth" | "sixths" => 6,
        "seventh" | "sevenths" => 7,
        "eighth" | "eighths" => 8,
        "ninth" | "ninths" => 9,
        "tenth" | "tenths" => 10,
        _ => return None,
    })
}

/// A matched-but-invalid complete construction is consumed with no replacement,
/// preventing its components from being independently reformatted or combined.
fn unit_format(
    text: &str,
    tokens: &[Token<'_>],
    end: usize,
    value: Option<&str>,
) -> Option<UnitFormat> {
    let unit = tokens.get(end)?;
    if !has_gap(text, tokens, end - 1, end) {
        return None;
    }
    match unit.lower.as_str() {
        name if named_denominator(name).is_some() => {
            let denominator = named_denominator(name)?;
            let replacement = value.and_then(|numerator| {
                unsigned_integer(numerator.strip_prefix('-').unwrap_or(numerator))?;
                Some(format!("{numerator}/{denominator}"))
            });
            Some(UnitFormat {
                end: end + 1,
                replacement,
            })
        }
        "dollar" | "dollars" | "buck" | "bucks" => {
            let mut final_end = end + 1;
            let cent_start = if tokens
                .get(final_end)
                .is_some_and(|token| token.lower == "and")
                && has_gap(text, tokens, end, final_end)
            {
                final_end + 1
            } else {
                final_end
            };
            let cent_previous = cent_start.saturating_sub(1);
            let mut paired = false;
            let mut cent_value = None;
            if let Some(first_cent) = tokens.get(cent_start)
                && first_cent.atom.is_some()
                && !matches!(first_cent.atom, Some(Atom::And | Atom::Of | Atom::Oh))
                && has_gap(text, tokens, cent_previous, cent_start)
            {
                let (cent_end, parsed) = scalar(text, tokens, cent_start);
                if tokens
                    .get(cent_end)
                    .is_some_and(|token| matches!(token.lower.as_str(), "cent" | "cents"))
                    && has_gap(text, tokens, cent_end - 1, cent_end)
                {
                    paired = true;
                    final_end = cent_end + 1;
                    cent_value = parsed
                        .as_deref()
                        .and_then(unsigned_integer)
                        .filter(|value| *value <= 99);
                }
            }
            let replacement = value.and_then(|value| {
                if paired {
                    money(value, Some(cent_value?))
                } else {
                    money(value, None)
                }
            });
            Some(UnitFormat {
                end: final_end,
                replacement,
            })
        }
        "cent" | "cents" => {
            let replacement = value.and_then(|value| {
                let (sign, value) = value
                    .strip_prefix('-')
                    .map_or(("", value), |value| ("-", value));
                let cents = unsigned_integer(value)?;
                Some(format!("{sign}${}.{:02}", cents / 100, cents % 100))
            });
            Some(UnitFormat {
                end: end + 1,
                replacement,
            })
        }
        "percent" => Some(UnitFormat {
            end: end + 1,
            replacement: value
                .filter(|value| {
                    value
                        .bytes()
                        .all(|ch| ch.is_ascii_digit() || matches!(ch, b'.' | b'-'))
                })
                .map(|value| format!("{value}%")),
        }),
        "per"
            if tokens
                .get(end + 1)
                .is_some_and(|token| token.lower == "cent")
                && has_gap(text, tokens, end, end + 1) =>
        {
            Some(UnitFormat {
                end: end + 2,
                replacement: value
                    .filter(|value| {
                        value
                            .bytes()
                            .all(|ch| ch.is_ascii_digit() || matches!(ch, b'.' | b'-'))
                    })
                    .map(|value| format!("{value}%")),
            })
        }
        "out"
            if tokens.get(end + 1).is_some_and(|token| token.lower == "of")
                && has_gap(text, tokens, end, end + 1) =>
        {
            let denominator_start = end + 2;
            let first = tokens.get(denominator_start)?;
            if first.atom.is_none()
                || matches!(first.atom, Some(Atom::And | Atom::Of | Atom::Oh))
                || !has_gap(text, tokens, end + 1, denominator_start)
            {
                return None;
            }
            let (denominator_end, denominator) = scalar(text, tokens, denominator_start);
            let replacement = value.and_then(|numerator| {
                let unsigned = numerator.strip_prefix('-').unwrap_or(numerator);
                unsigned_integer(unsigned)?;
                let denominator = unsigned_integer(denominator.as_deref()?)?;
                if denominator == 0 {
                    return None;
                }
                Some(format!("{numerator}/{denominator}"))
            });
            Some(UnitFormat {
                end: denominator_end,
                replacement,
            })
        }
        _ => None,
    }
}

fn is_calendar(word: &str) -> bool {
    matches!(
        word,
        "january"
            | "february"
            | "march"
            | "april"
            | "may"
            | "june"
            | "july"
            | "august"
            | "september"
            | "october"
            | "november"
            | "december"
            | "monday"
            | "tuesday"
            | "wednesday"
            | "thursday"
            | "friday"
            | "saturday"
            | "sunday"
            | "date"
            | "year"
    )
}

fn context_protects(text: &str, tokens: &[Token<'_>], start: usize, end: usize) -> bool {
    let candidate = &tokens[start..end];
    let before = &text[..candidate[0].start];
    let after = &text[candidate.last().expect("nonempty candidate").end..];
    let previous = start.checked_sub(1).map(|index| &tokens[index]);
    let next = tokens.get(end);
    if candidate.len() == 1 && candidate[0].lower == "one" {
        let no_one = previous.is_some_and(|token| {
            token.lower == "no" && gap_is_joinable(&text[token.end..candidate[0].start])
        });
        let one_another = next.is_some_and(|token| token.lower == "another");
        let one_and_only = next.is_some_and(|token| token.lower == "and")
            && tokens
                .get(end + 1)
                .is_some_and(|token| token.lower == "only");
        if no_one || one_another || one_and_only {
            return true;
        }
    }
    if previous.is_some_and(|token| is_calendar(&token.lower))
        || next.is_some_and(|token| is_calendar(&token.lower))
    {
        return true;
    }
    if previous.is_some_and(|token| {
        matches!(
            token.lower.as_str(),
            "code"
                | "pin"
                | "password"
                | "serial"
                | "version"
                | "build"
                | "model"
                | "ip"
                | "zip"
                | "postal"
                | "phone"
                | "telephone"
                | "extension"
                | "ext"
                | "account"
                | "invoice"
                | "order"
                | "reference"
                | "ref"
                | "ticket"
                | "id"
        )
    }) {
        return true;
    }
    if before.ends_with(['#', '@', '/', '\\']) || after.starts_with(['@', '/', '\\']) {
        return true;
    }
    if next.is_some_and(|token| {
        matches!(
            token.lower.as_str(),
            "am" | "pm"
                | "o'clock"
                | "oclock"
                | "first"
                | "third"
                | "fourth"
                | "fifth"
                | "sixth"
                | "seventh"
                | "eighth"
                | "ninth"
                | "tenth"
                | "trillion"
                | "quadrillion"
        )
    }) {
        return true;
    }
    let suffix = after.trim_start().to_ascii_lowercase();
    if suffix.starts_with("a.m.") || suffix.starts_with("p.m.") || after.starts_with(':') {
        return true;
    }
    let currency = next.is_some_and(|token| {
        matches!(
            token.lower.as_str(),
            "bucks" | "dollars" | "dollar" | "usd" | "cents"
        )
    }) || before.trim_end().ends_with('$');
    if previous.is_some_and(|token| token.lower == "at") && !currency {
        let atoms: Vec<_> = candidate.iter().filter_map(|token| token.atom).collect();
        if !atoms.iter().any(|atom| {
            matches!(
                atom,
                Atom::Hundred | Atom::Scale(_) | Atom::Grand | Atom::Decimal
            )
        }) && atoms.len() >= 2
        {
            return true;
        }
    }
    if candidate
        .iter()
        .any(|token| token.atom == Some(Atom::Grand))
        && next.is_some_and(|token| {
            matches!(
                token.lower.as_str(),
                "total" | "piano" | "pianos" | "jury" | "entrance" | "prize" | "canyon"
            )
        })
    {
        return true;
    }
    // A dot after a domain label is not the leading decimal construction.
    if candidate[0].lower == "dot"
        && let Some(previous) = previous
        && !matches!(
            previous.lower.as_str(),
            "is" | "was"
                | "equals"
                | "add"
                | "subtract"
                | "to"
                | "by"
                | "of"
                | "about"
                | "use"
                | "set"
                | "value"
                | "than"
        )
    {
        return true;
    }
    // Attached punctuation/name fragments are identifiers, not number prose.
    if let Some(previous) = previous {
        let gap = &text[previous.end..candidate[0].start];
        if !gap.is_empty()
            && !gap.chars().any(char::is_whitespace)
            && gap.chars().any(|ch| matches!(ch, '.' | '-' | ':' | '/'))
        {
            return true;
        }
    }
    if let Some(next) = next {
        let gap = &text[candidate.last().expect("nonempty candidate").end..next.start];
        if !gap.is_empty()
            && !gap.chars().any(char::is_whitespace)
            && gap.chars().any(|ch| matches!(ch, '.' | '-' | ':' | '/'))
        {
            return true;
        }
    }
    false
}

/// Format supported spoken quantities while retaining unsupported/ambiguous
/// phrases and all existing digit-only literals byte for byte.
fn normalize_quantities(text: &str) -> String {
    static TOKENS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"[\p{L}\p{N}_]+(?:['’][\p{L}\p{N}_]+)?").expect("constant number token pattern")
    });
    static LITERALS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"https?://[^\s]+|[\p{L}\p{N}_.+\-]+@[\p{L}\p{N}_.\-]+\.[A-Za-z]{2,}")
            .expect("constant literal pattern")
    });
    let literal_ranges: Vec<_> = LITERALS
        .find_iter(text)
        .map(|item| (item.start(), item.end()))
        .collect();
    let tokens: Vec<_> = TOKENS
        .find_iter(text)
        .map(|item| {
            let lower = item.as_str().to_ascii_lowercase();
            let atom = atom(&lower);
            Token {
                start: item.start(),
                end: item.end(),
                raw: item.as_str(),
                lower,
                atom,
            }
        })
        .collect();
    let mut output = String::with_capacity(text.len());
    let mut copied = 0;
    let mut start = 0;
    while start < tokens.len() {
        if tokens[start].atom.is_none()
            || matches!(tokens[start].atom, Some(Atom::And | Atom::Of | Atom::Oh))
        {
            start += 1;
            continue;
        }
        let (mut end, value) = scalar(text, &tokens, start);
        let numeric_end = end;
        // Keep mixed-number speech intact rather than joining its cardinal
        // and fraction into a different quantity.
        if tokens
            .get(end)
            .is_some_and(|token| token.atom == Some(Atom::And))
            && has_gap(text, &tokens, end - 1, end)
            && tokens
                .get(end + 1)
                .is_some_and(|token| matches!(token.atom, Some(Atom::Article | Atom::Number(_))))
            && has_gap(text, &tokens, end, end + 1)
        {
            let (fraction_end, _) = scalar(text, &tokens, end + 1);
            if tokens
                .get(fraction_end)
                .is_some_and(|token| named_denominator(&token.lower).is_some())
                && has_gap(text, &tokens, fraction_end - 1, fraction_end)
            {
                start = fraction_end + 1;
                continue;
            }
        }
        let article_fraction = end == start + 1
            && tokens[start].atom == Some(Atom::Article)
            && tokens
                .get(end)
                .is_some_and(|token| named_denominator(&token.lower).is_some());
        let unit_value = if article_fraction {
            Some("1")
        } else {
            value.as_deref()
        };
        let unit = unit_format(text, &tokens, end, unit_value);
        if let Some(unit) = &unit {
            end = unit.end;
        }
        let candidate = &tokens[start..end];
        let first = candidate[0].start;
        let last = candidate.last().expect("nonempty candidate").end;
        let has_word = candidate
            .iter()
            .any(|token| !token.raw.bytes().all(|ch| ch.is_ascii_digit()));
        let literal = literal_ranges
            .iter()
            .any(|(begin, finish)| first < *finish && last > *begin);
        let replacement = if let Some(unit) = &unit {
            unit.replacement.clone()
        } else if has_word {
            value
        } else {
            None
        };
        let existing_currency = text[..first].ends_with('$')
            || text[..first].ends_with("$-")
            || text[..first].ends_with("-$");
        let named_fraction = unit.is_some()
            && tokens
                .get(numeric_end)
                .is_some_and(|token| named_denominator(&token.lower).is_some());
        let context_end = if named_fraction { end } else { numeric_end };
        let unsupported_bare_negative = tokens[start].lower == "negative"
            && start > 0
            && tokens[start - 1].atom.is_some_and(|atom| {
                matches!(
                    atom,
                    Atom::Number(_) | Atom::Hundred | Atom::Scale(_) | Atom::Grand
                )
            })
            && gap_is_joinable(&text[tokens[start - 1].end..tokens[start].start]);
        if (has_word || unit.is_some())
            && !literal
            && !(unit.is_some() && existing_currency)
            && !unsupported_bare_negative
            && !context_protects(text, &tokens, start, context_end)
            && let Some(replacement) = replacement
        {
            output.push_str(&text[copied..first]);
            output.push_str(&replacement);
            copied = last;
        }
        start = end;
    }
    output.push_str(&text[copied..]);
    output
}

// Only a syntactically numeric operand can give an operator its math meaning.
// Compact slash fractions and compact hyphen dates/ranges are operands or
// identifiers, and are never inferred to be binary operators.
const MATH_NUMBER: &str = r"(?:-\$|\$-?|-)?\d+(?:,\d{3})*(?:\.\d+)?(?:/\d+)?%?";

fn math_span_protected(text: &str, start: usize, end: usize) -> bool {
    let blocked = |ch: char| ch.is_alphanumeric() || matches!(ch, '_' | '.' | '/' | ':' | '-');
    if text[..start].chars().next_back().is_some_and(blocked)
        || text[end..].chars().next().is_some_and(blocked)
    {
        return true;
    }
    let previous = text[..start]
        .split_whitespace()
        .next_back()
        .unwrap_or("")
        .trim_matches(|ch: char| !ch.is_alphanumeric())
        .to_ascii_lowercase();
    if matches!(
        previous.as_str(),
        "code"
            | "pin"
            | "password"
            | "serial"
            | "version"
            | "build"
            | "model"
            | "ip"
            | "zip"
            | "phone"
            | "telephone"
            | "account"
            | "invoice"
            | "reference"
            | "ticket"
            | "id"
    ) {
        return true;
    }
    static LITERALS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"https?://[^\s]+|[\p{L}\p{N}_.+\-]+@[\p{L}\p{N}_.\-]+\.[A-Za-z]{2,}")
            .expect("constant math literal pattern")
    });
    LITERALS
        .find_iter(text)
        .any(|literal| start < literal.end() && end > literal.start())
}

fn normalize_operators(text: &str) -> String {
    static OPERATORS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)\b(?:plus|minus|divided[ \t]+by|multiplied[ \t]+by|times|x)\b|[+*/-]")
            .expect("constant binary operator pattern")
    });
    static LEFT: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(&format!(r"(?P<number>{MATH_NUMBER})[ \t]*$"))
            .expect("constant left operand pattern")
    });
    static RIGHT: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(&format!(r"^[ \t]*(?P<number>{MATH_NUMBER})"))
            .expect("constant right operand pattern")
    });
    let mut result = String::with_capacity(text.len());
    let mut copied = 0;
    for operator in OPERATORS.find_iter(text) {
        let word = operator.as_str().to_ascii_lowercase();
        let before_space = text[..operator.start()]
            .chars()
            .next_back()
            .is_some_and(char::is_whitespace);
        let after_space = text[operator.end()..]
            .chars()
            .next()
            .is_some_and(char::is_whitespace);
        if matches!(word.as_str(), "-" | "/" | "x") && !before_space && !after_space {
            continue;
        }
        let Some(left) = LEFT
            .captures(&text[..operator.start()])
            .and_then(|capture| capture.name("number"))
        else {
            continue;
        };
        let Some(right) = RIGHT
            .captures(&text[operator.end()..])
            .and_then(|capture| capture.name("number"))
        else {
            continue;
        };
        let expression_end = operator.end() + right.end();
        if math_span_protected(text, left.start(), expression_end) {
            continue;
        }
        let replacement = match word.as_str() {
            "plus" | "+" => "+",
            "minus" | "-" => "-",
            "times" | "x" => "x",
            "*" => "*",
            word if word.starts_with("divided") => "/",
            word if word.starts_with("multiplied") => "x",
            _ => continue,
        };
        let edit_start = left.end();
        let edit_end = operator.end() + right.start();
        if edit_start < copied {
            continue;
        }
        result.push_str(&text[copied..edit_start]);
        result.push(' ');
        result.push_str(replacement);
        result.push(' ');
        copied = edit_end;
    }
    result.push_str(&text[copied..]);
    result
}

/// Format quantities and binary operators without evaluating expressions.
pub fn normalize(text: &str) -> String {
    normalize_operators(&normalize_quantities(text))
}

/// Ordered recognized math spans, after normalization. Kept separate from the
/// ordinary quantity multiset so operand/operator order cannot be exchanged.
pub(crate) fn math_fingerprints(text: &str) -> Vec<String> {
    static EXPRESSIONS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(&format!(
            r"{MATH_NUMBER}(?:[ \t]+[+x*/-][ \t]+{MATH_NUMBER})+"
        ))
        .expect("constant math expression pattern")
    });
    EXPRESSIONS
        .find_iter(text)
        .filter(|expression| !math_span_protected(text, expression.start(), expression.end()))
        .map(|expression| {
            expression
                .as_str()
                .split_whitespace()
                .map(|part| {
                    if part == "*" {
                        "x".to_owned()
                    } else {
                        part.replace(',', "").replace("$-", "-$")
                    }
                })
                .collect::<Vec<_>>()
                .join(" ")
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::normalize;

    #[test]
    fn cardinals_and_us_grouped_forms() {
        for (spoken, digits) in [
            ("one twenty-five", "125"),
            ("one twentyfive", "125"),
            ("one hundred twenty five", "125"),
            ("one hundred and twenty-five", "125"),
            ("Thousand 50", "1050"),
            ("thousand fifty", "1050"),
            ("one thousand fifty", "1050"),
            ("twelve hundred", "1200"),
            ("twenty twenty-seven", "2027"),
            ("a hundred", "100"),
            ("a thousand", "1000"),
            ("a grand", "1000"),
            ("two grand", "2000"),
            ("a couple hundred", "200"),
            ("a couple of hundred", "200"),
            (
                "one billion two million three thousand four hundred five",
                "1002003405",
            ),
            (
                "nine hundred ninety-nine billion nine hundred ninety-nine million nine hundred ninety-nine thousand nine hundred ninety-nine",
                "999999999999",
            ),
            ("Pay one twenty-five bucks.", "Pay $125."),
        ] {
            assert_eq!(normalize(spoken), digits, "{spoken}");
        }
    }

    #[test]
    fn decimals_preserve_precision_and_digit_group_order() {
        for (spoken, digits) in [
            ("one point two five", "1.25"),
            ("one dot twenty-five", "1.25"),
            ("point zero five", "0.05"),
            ("zero point zero zero five", "0.005"),
            ("twelve point fifty", "12.50"),
            ("1 point 25", "1.25"),
            ("minus three point five", "-3.5"),
            ("negative three point five", "-3.5"),
            ("point oh five", "0.05"),
            ("one point five thousand", "1.5 thousand"),
            ("two point five grand", "2.5 grand"),
            ("twenty-five point five percent", "25.5%"),
        ] {
            assert_eq!(normalize(spoken), digits, "{spoken}");
        }
    }

    #[test]
    fn ambiguous_or_unsupported_values_are_retained() {
        for input in [
            "Meet at one twenty-five pm.",
            "Meet at one twenty-five.",
            "January twenty-five",
            "twenty-five January",
            "code one twenty-five",
            "PIN one two three",
            "version one point two",
            "example dot com",
            "example dot one",
            "report.pdf",
            "https://one.example.com/twenty-five",
            "one.twenty-five@example.com",
            "1.25",
            "212-555-0125",
            "192.168.1.1",
            "11/03/2026",
            "one thousand million",
            "one trillion",
            "one two three",
            "one point five million two hundred",
            "a grand total",
            "two grand pianos",
        ] {
            assert_eq!(normalize(input), input, "{input}");
        }
        assert_eq!(normalize("Wait one second."), "Wait 1 second.");
        assert_eq!(normalize("Wait two seconds."), "Wait 2 seconds.");
        for input in [
            "No one called.",
            "They help one another.",
            "The one and only.",
        ] {
            assert_eq!(normalize(input), input);
        }
    }

    #[test]
    fn dollars_cents_percent_and_explicit_fractions() {
        for (spoken, expected) in [
            ("twelve dollars and fifty cents", "$12.50"),
            ("twelve dollars fifty cents", "$12.50"),
            ("twelve dollars", "$12"),
            ("fifty cents", "$0.50"),
            ("one hundred fifty cents", "$1.50"),
            ("twelve point fifty dollars", "$12.50"),
            ("12.50 dollars", "$12.50"),
            ("minus 12.50 dollars", "-$12.50"),
            ("negative 12.50 dollars", "-$12.50"),
            ("minus twelve dollars and fifty cents", "-$12.50"),
            ("negative twelve point five dollars", "-$12.50"),
            ("minus fifty cents", "-$0.50"),
            ("twenty-five percent", "25%"),
            ("twenty-five per cent", "25%"),
            ("zero point five percent", "0.5%"),
            ("12.50 percent", "12.50%"),
            ("one out of four", "1/4"),
            ("12 dollars and 50 cents", "$12.50"),
            ("25 percent", "25%"),
            ("1 out of 4", "1/4"),
            ("1 out of four", "1/4"),
            ("two out of four", "2/4"),
            ("zero out of four", "0/4"),
            ("five out of four", "5/4"),
        ] {
            assert_eq!(normalize(spoken), expected, "{spoken}");
        }
        for input in [
            "twelve dollars and one hundred fifty cents",
            "one out of zero",
            "one point five out of four",
            "code one out of four",
            "version 12.50 percent",
        ] {
            assert_eq!(normalize(input), input, "{input}");
        }
        assert_eq!(normalize("Walk out of four rooms."), "Walk out of 4 rooms.");
        assert_eq!(
            normalize("twenty-five percentage points"),
            "25 percentage points"
        );
        for input in ["$12.50", "-$12.50", "25%", "1/4"] {
            assert_eq!(normalize(input), input);
        }
    }

    #[test]
    fn named_fractions_preserve_ordinals_and_mixed_speech() {
        for (spoken, expected) in [
            ("one fourth", "1/4"),
            ("three quarters", "3/4"),
            ("a half", "1/2"),
            ("two thirds", "2/3"),
            ("five tenths", "5/10"),
            ("1 fourth", "1/4"),
            ("minus one fourth", "-1/4"),
        ] {
            assert_eq!(normalize(spoken), expected, "{spoken}");
        }
        for input in [
            "fourth task",
            "January fourth",
            "one and a half",
            "one and three quarters",
        ] {
            assert_eq!(normalize(input), input, "{input}");
        }
    }

    #[test]
    fn binary_operators_and_unary_signs_are_distinct() {
        for (spoken, expected) in [
            ("thirteen minus fifty", "13 - 50"),
            ("minus fifty", "-50"),
            ("negative fifty", "-50"),
            ("thirteen minus negative fifty", "13 - -50"),
            ("13 -50", "13 - 50"),
            ("one plus one", "1 + 1"),
            ("1 divided by 1", "1 / 1"),
            ("one multiplied by one", "1 x 1"),
            ("one times negative two", "1 x -2"),
            ("one divided by zero", "1 / 0"),
            ("one plus two multiplied by three", "1 + 2 x 3"),
            ("twelve dollars plus fifty cents", "$12 + $0.50"),
            ("one fourth minus one fourth", "1/4 - 1/4"),
        ] {
            assert_eq!(normalize(spoken), expected, "{spoken}");
        }
        for input in [
            "13 - 50",
            "-50",
            "5 * -2",
            "13-50",
            "212-555-0125",
            "2026-11-03",
            "1/4",
            "code 13 -50",
        ] {
            assert_eq!(normalize(input), input, "{input}");
        }
    }
}
