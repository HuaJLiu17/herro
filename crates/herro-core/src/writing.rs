//! Deterministic cleanup, spoken formatting and exact snippet/literal handling.

use crate::app_context::{casefold, classify};
use crate::cleanup::clean;
use crate::fidelity::{
    detail_problem, literal_values, python_regex, python_trim, resolve_numeric_corrections,
};
use fancy_regex::{Captures, Regex as FancyRegex};
use regex::Regex;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

pub const STYLES: &[&str] = &["natural", "verbatim"];
pub type Replacements = Vec<(String, String)>;

fn text<'a>(value: &'a Value, key: &str) -> &'a str {
    value.get(key).and_then(Value::as_str).unwrap_or("")
}

pub fn prompt_data(context: &Value) -> String {
    let suffix = |value: &str, count: usize| {
        value
            .chars()
            .skip(value.chars().count().saturating_sub(count))
            .collect::<String>()
    };
    let prefix = |value: &str, count: usize| value.chars().take(count).collect::<String>();
    let mut parts = vec![
        suffix(text(context, "before"), 1600),
        prefix(text(context, "selected"), 4000),
        prefix(text(context, "after"), 600),
    ];
    if !text(context, "app").is_empty() {
        parts.push(format!("App: {}", prefix(text(context, "app"), 80)));
    }
    if !text(context, "title").is_empty() {
        parts.push(format!("Window: {}", prefix(text(context, "title"), 180)));
    }
    parts
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn spoken_format(text: &str) -> String {
    let text = resolve_numeric_corrections(text);
    static MONTHS: LazyLock<FancyRegex> = LazyLock::new(|| {
        python_regex(
            r"(?i)\b(January|February|March|April|May|June|July|August|September|October|November|December)(\d+)\s*(st|nd|rd|th)?\b",
        )
    });
    let text = MONTHS
        .replace_all(&text, |capture: &Captures<'_>| {
            format!(
                "{} {}{}",
                &capture[1],
                &capture[2],
                capture.get(3).map_or("", |item| item.as_str())
            )
        })
        .into_owned();
    static MARKERS: LazyLock<FancyRegex> =
        LazyLock::new(|| python_regex(r"(?i)\b(first|second|third|fourth|fifth|sixth)\b[:,]?\s*"));
    let markers: Vec<_> = MARKERS
        .captures_iter(&text)
        .filter_map(Result::ok)
        .collect();
    let order: Vec<_> = markers
        .iter()
        .map(|capture| capture[1].to_lowercase())
        .collect();
    if markers.len() >= 2
        && order[0] == "first"
        && order[1] == "second"
        && order.iter().collect::<HashSet<_>>().len() == order.len()
    {
        let prefix = text[..markers[0].get(0).expect("full marker capture").start()]
            .trim_matches([' ', ',', ':', '.']);
        static PREFIX: LazyLock<FancyRegex> = LazyLock::new(|| {
            python_regex(r"(?i)\b(things|tasks|steps|items|points|reasons|priorities)\b")
        });
        if prefix.is_empty() || PREFIX.is_match(prefix).unwrap_or(false) {
            let items: Vec<_> = markers
                .iter()
                .enumerate()
                .map(|(index, capture)| {
                    let start = capture.get(0).expect("full marker capture").end();
                    let end = markers
                        .get(index + 1)
                        .and_then(|next| next.get(0))
                        .map_or(text.len(), |next| next.start());
                    text[start..end].trim_matches([' ', ',', ';', '.'])
                })
                .collect();
            if items.iter().all(|item| !item.is_empty()) {
                let prefix = if prefix.is_empty() {
                    String::new()
                } else {
                    format!("{prefix}:\n")
                };
                return prefix
                    + &items
                        .iter()
                        .map(|item| format!("• {item}"))
                        .collect::<Vec<_>>()
                        .join("\n");
            }
        }
    }
    static QUOTED_CUE: LazyLock<FancyRegex> = LazyLock::new(|| {
        python_regex(r#"(?i)\b(?:say|saying|phrase|words?)\s+["']?new (?:line|paragraph)\b"#)
    });
    if QUOTED_CUE.is_match(&text).unwrap_or(false) {
        return python_trim(&text).to_owned();
    }
    static PARAGRAPH: LazyLock<FancyRegex> =
        LazyLock::new(|| python_regex(r"(?i)\s*\bnew paragraph\b[,.]?\s*"));
    static LINE: LazyLock<FancyRegex> =
        LazyLock::new(|| python_regex(r"(?i)\s*\bnew line\b[,.]?\s*"));
    let text = PARAGRAPH.replace_all(&text, "\n\n");
    python_trim(&LINE.replace_all(&text, "\n")).to_owned()
}

pub fn style_for(settings: &Value, app: &str, title: &str, site: &str, category: &str) -> String {
    let (inferred_site, inferred_category) = classify(app, title, "");
    let site = if site.is_empty() {
        inferred_site.as_str()
    } else {
        site
    };
    let category = if category.is_empty() || category == "other" {
        inferred_category.as_str()
    } else {
        category
    };
    let mut style = settings
        .get("writing_style")
        .and_then(Value::as_str)
        .unwrap_or("natural")
        .to_owned();
    if let Some(profiles) = settings.get("app_styles").and_then(Value::as_object) {
        for key in [
            format!("category:{category}"),
            casefold(app),
            format!("site:{site}"),
        ] {
            if let Some(value) = profiles.get(&key).and_then(Value::as_str) {
                style = value.to_owned();
            }
        }
        let mut rules: Vec<_> = profiles.iter().collect();
        rules.sort_by_key(|(rule, _)| rule.chars().count());
        let app = casefold(app);
        let title = casefold(title);
        for (rule, value) in rules {
            if let Some((process, contains)) = rule.split_once('|')
                && process == app
                && !contains.is_empty()
                && title.contains(contains)
            {
                style = value.as_str().unwrap_or("").to_owned();
            }
        }
    }
    if STYLES.contains(&style.as_str()) {
        style
    } else {
        "natural".to_owned()
    }
}

pub fn mask_snippets(text: &str, snippets: &Value) -> Result<(String, Replacements), String> {
    let mut snippets: Vec<_> = snippets
        .as_array()
        .map(|array| array.iter().collect())
        .unwrap_or_default();
    snippets.sort_by_key(|entry| std::cmp::Reverse(self::text(entry, "trigger").chars().count()));
    let mut output = text.to_owned();
    let mut replacements = Vec::new();
    for snippet in snippets {
        let trigger = python_trim(self::text(snippet, "trigger"));
        if trigger.is_empty() {
            continue;
        }
        let pattern = format!(
            r"(?i)(?<![\p{{L}}\p{{N}}_]){}(?![\p{{L}}\p{{N}}_])",
            regex::escape(trigger)
        );
        let regex =
            FancyRegex::new(&pattern).map_err(|error| format!("snippet pattern: {error}"))?;
        let mut next = String::new();
        let mut position = 0;
        for matched in regex.find_iter(&output) {
            let matched = matched.map_err(|error| format!("snippet matching: {error}"))?;
            next.push_str(&output[position..matched.start()]);
            let key = format!("HERROSNIPPET{}TOKEN", replacements.len());
            next.push_str(&key);
            replacements.push((key, self::text(snippet, "text").to_owned()));
            position = matched.end();
        }
        next.push_str(&output[position..]);
        output = next;
    }
    Ok((output, replacements))
}

pub fn restore_snippets(text: &str, replacements: &Replacements) -> Result<String, String> {
    let mut result = text.to_owned();
    for (key, value) in replacements {
        if result.matches(key).count() != 1 {
            return Err("A snippet was changed by the writer".into());
        }
        result = result.replace(key, value);
    }
    Ok(result)
}

pub fn mask_literals(text: &str) -> (String, Replacements) {
    let mut result = String::new();
    let mut position = 0;
    let mut replacements = Vec::new();
    for literal in literal_values(text) {
        // Find from the previous end, preserving repeated equal literals independently.
        let start = position
            + text[position..]
                .find(literal)
                .expect("literal is a source substring");
        result.push_str(&text[position..start]);
        let value = literal.trim_end_matches(['.', ',', ';', '!', '?']);
        let key = format!("HERROLITERAL{}TOKEN", replacements.len());
        result.push_str(&key);
        result.push_str(&literal[value.len()..]);
        replacements.push((key, value.to_owned()));
        position = start + literal.len();
    }
    result.push_str(&text[position..]);
    (result, replacements)
}

pub fn safe_dictation(source: &str, candidate: &str) -> bool {
    if !detail_problem(source, candidate, true, &[]).is_empty()
        || python_trim(candidate).is_empty()
        || candidate.chars().count() > (source.chars().count() * 3 + 200).max(600)
    {
        return false;
    }
    if literal_values(source)
        .iter()
        .any(|literal| !candidate.contains(literal.trim_end_matches(['.', ',', ';', '!', '?'])))
    {
        return false;
    }
    static SOURCE_NEGATION: LazyLock<FancyRegex> =
        LazyLock::new(|| python_regex(r"(?i)\b(?:do not|don't|cannot|can't|never|not)\b"));
    static CANDIDATE_NEGATION: LazyLock<FancyRegex> =
        LazyLock::new(|| python_regex(r"(?i)\b(?:do not|don't|cannot|can't|never|not|no)\b"));
    if SOURCE_NEGATION.is_match(source).unwrap_or(false)
        && !CANDIDATE_NEGATION.is_match(candidate).unwrap_or(false)
    {
        return false;
    }
    static SIMPLE_WORDS: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"[\p{L}\p{Nl}\p{No}]+").expect("constant overlap words"));
    let count = |text: &str| {
        let mut count = HashMap::new();
        for found in SIMPLE_WORDS.find_iter(&casefold(text)) {
            *count.entry(found.as_str().to_owned()).or_insert(0usize) += 1;
        }
        count
    };
    let source_words = count(source);
    let candidate_words = count(candidate);
    let source_total: usize = source_words.values().sum();
    let candidate_total: usize = candidate_words.values().sum();
    if source_total >= 3 && candidate_total >= 3 {
        let common: usize = candidate_words
            .iter()
            .map(|(word, count)| (*count).min(source_words.get(word).copied().unwrap_or(0)))
            .sum();
        if common as f64 / (candidate_total as f64) < 0.4 {
            return false;
        }
    }
    true
}

/// Protect the user's vocabulary and snippet triggers while formatting numbers.
/// Restore the source spelling before ordinary cleanup so aliases still follow
/// the existing dictionary precedence. The punctuation alias `dot`/`point` must
/// remain available to the decimal grammar before it can become a period.
fn numeric_source_mask(
    source: &str,
    entries: &Value,
    snippets: &Value,
) -> Result<(String, Replacements), String> {
    let mut phrases = Vec::new();
    if let Some(entries) = entries.as_array() {
        for entry in entries {
            let canonical = text(entry, "word");
            if canonical.chars().any(char::is_alphabetic) {
                phrases.push(canonical.to_owned());
            }
            if let Some(aliases) = entry.get("sounds_like").and_then(Value::as_array) {
                for alias in aliases.iter().filter_map(Value::as_str) {
                    if canonical == "." && matches!(casefold(alias).as_str(), "dot" | "point") {
                        continue;
                    }
                    if alias.chars().any(char::is_alphabetic) {
                        phrases.push(alias.to_owned());
                    }
                }
            }
        }
    }
    if let Some(snippets) = snippets.as_array() {
        phrases.extend(
            snippets
                .iter()
                .map(|snippet| text(snippet, "trigger").to_owned()),
        );
    }
    phrases.sort_by_key(|phrase| std::cmp::Reverse(phrase.chars().count()));
    let mut result = source.to_owned();
    let mut replacements = Vec::new();
    for phrase in phrases {
        let phrase = python_trim(&phrase);
        if phrase.is_empty() {
            continue;
        }
        let pattern = format!(
            r"(?i)(?<![\p{{L}}\p{{N}}_]){}(?![\p{{L}}\p{{N}}_])",
            regex::escape(phrase)
        );
        let regex = FancyRegex::new(&pattern)
            .map_err(|error| format!("number protection pattern: {error}"))?;
        let mut next = String::new();
        let mut copied = 0;
        for matched in regex.find_iter(&result) {
            let matched =
                matched.map_err(|error| format!("number protection matching: {error}"))?;
            next.push_str(&result[copied..matched.start()]);
            let mut token_index = replacements.len();
            let key = loop {
                let key = format!("HERROPROTECTED{token_index}TOKEN");
                if !source.contains(&key)
                    && !replacements.iter().any(|(existing, _)| existing == &key)
                {
                    break key;
                }
                token_index += 1;
            };
            next.push_str(&key);
            replacements.push((key, matched.as_str().to_owned()));
            copied = matched.end();
        }
        next.push_str(&result[copied..]);
        result = next;
    }
    Ok((result, replacements))
}

pub fn process(
    raw: &str,
    settings: &Value,
    entries: &Value,
    snippets: &Value,
    context: &Value,
    speech: Option<f64>,
) -> Result<Value, String> {
    let style = style_for(
        settings,
        text(context, "app"),
        text(context, "title"),
        text(context, "site"),
        text(context, "category"),
    );
    if style == "verbatim"
        || context
            .get("protected")
            .and_then(Value::as_bool)
            .unwrap_or(false)
    {
        return Ok(
            json!({"text":python_trim(raw),"source":raw,"edited":false,"seconds":0,"warning":"","style":style}),
        );
    }
    let (literal_masked, literals) = mask_literals(raw);
    let (number_masked, protected_phrases) =
        numeric_source_mask(&literal_masked, entries, snippets)?;
    let number_formatted = crate::numbers::normalize(&number_masked);
    let number_formatted = restore_snippets(&number_formatted, &protected_phrases)?;
    let cleaned = spoken_format(&clean(
        &number_formatted,
        entries,
        settings
            .get("remove_fillers")
            .and_then(Value::as_bool)
            .unwrap_or(true),
        speech,
    ));
    let baseline = restore_snippets(&cleaned, &literals)?;
    let (masked, mut replacements) = mask_snippets(&cleaned, snippets)?;
    replacements.extend(literals);
    let result = restore_snippets(&masked, &replacements)?;
    Ok(
        json!({"text":result,"source":baseline,"edited":result != baseline,"seconds":0,"warning":"","style":style}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spoken_formatting_is_explicit() {
        assert_eq!(
            spoken_format("First inspect pump. Second call vendor."),
            "• inspect pump\n• call vendor"
        );
        assert_eq!(
            spoken_format("We should say new paragraph here."),
            "We should say new paragraph here."
        );
        assert_eq!(
            spoken_format("One new paragraph two new line three"),
            "One\n\ntwo\nthree"
        );
        assert_eq!(spoken_format("January12 th"), "January 12th");
    }

    #[test]
    fn snippets_are_exact_whole_phrases_and_each_instance_has_a_token() {
        let snippets = json!([{"trigger":"my signature","text":"Hua\nA precise signature."}]);
        let (masked, replacements) =
            mask_snippets("Use my signature and my signature today.", &snippets).unwrap();
        assert_eq!(replacements.len(), 2);
        assert_eq!(
            restore_snippets(&masked, &replacements)
                .unwrap()
                .matches("A precise signature.")
                .count(),
            2
        );
        assert!(restore_snippets("Missing token", &replacements).is_err());
        assert_eq!(
            mask_snippets("wordplay", &json!([{"trigger":"word","text":"X"}]))
                .unwrap()
                .0,
            "wordplay"
        );
    }

    #[test]
    fn styles_preserve_category_site_window_precedence() {
        let settings = json!({"writing_style":"natural","app_styles":{"chrome":"natural","chrome|gmail":"verbatim","category:email":"verbatim","site:gmail":"natural"}});
        assert_eq!(
            style_for(&settings, "Chrome", "Gmail - inbox", "", ""),
            "verbatim"
        );
        assert_eq!(style_for(&settings, "outlook", "", "", ""), "verbatim");
        assert_eq!(
            style_for(&settings, "chrome", "Budget", "gmail", "email"),
            "natural"
        );
    }

    #[test]
    fn detail_changes_fail_conservative_check() {
        assert!(safe_dictation("Set it to 5, actually 6.", "Set it to 6."));
        assert!(safe_dictation(
            "Check the pump and call the vendor.",
            "1. Check the pump.\n2. Call the vendor."
        ));
        assert!(!safe_dictation(
            "Do not approve the estimate. The pump is running.",
            "Approve the estimate. The pump is not running."
        ));
        assert!(!safe_dictation("The cost is $12.50.", "The cost is $1250."));
    }

    #[test]
    fn process_keeps_verbatim_protected_fields_and_literal_text() {
        let snippets = json!([{"trigger":"my signature","text":"Private"}]);
        assert_eq!(
            process(
                " Um, my signature ",
                &json!({}),
                &json!([]),
                &snippets,
                &json!({"protected":true}),
                None
            )
            .unwrap()["text"],
            "Um, my signature"
        );
        assert_eq!(
            process(
                "Um, um, words.",
                &json!({"writing_style":"verbatim"}),
                &json!([]),
                &snippets,
                &json!({}),
                None
            )
            .unwrap()["text"],
            "Um, um, words."
        );
        for source in [
            "The cost is $1250.",
            "Do not approve it.",
            "Visit https://example.com/test",
            "Email a@example.com",
        ] {
            assert_eq!(
                process(source, &json!({}), &json!([]), &json!([]), &json!({}), None).unwrap()["text"],
                source
            );
        }
    }

    #[test]
    fn numeric_equivalence_preserves_quantity_and_sign_checks() {
        assert!(safe_dictation("one twenty-five", "125"));
        assert!(safe_dictation("one hundred twenty five", "125"));
        assert!(safe_dictation("one point two five", "1.25"));
        assert!(safe_dictation("minus three point five", "-3.5"));
        assert!(safe_dictation("negative three point five", "-3.5"));
        assert!(!safe_dictation("one hundred twenty five", "126"));
        assert!(!safe_dictation("one point two five", "1.26"));
        assert!(!safe_dictation("minus three point five", "3.5"));
        assert!(!safe_dictation("three point five", "-3.5"));
        assert!(!safe_dictation("-3.5", "3.5"));
        assert!(!safe_dictation("3.5", "-3.5"));
    }
}
