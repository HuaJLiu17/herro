//! Bounded app/site classification, with the Python implementation's precedence.

use serde_json::Value;
use std::collections::HashMap;
use std::sync::LazyLock;

pub fn casefold(text: &str) -> String {
    // Generated from Python 3.12 / Unicode 15.0.0, retaining the current app's
    // semantics even if the Rust toolchain uses a newer Unicode database.
    static MAPPING: LazyLock<HashMap<char, &'static str>> = LazyLock::new(|| {
        include_str!("data/python_casefold.tsv")
            .lines()
            .map(|line| {
                let (codepoint, replacement) =
                    line.split_once('\t').expect("generated casefold record");
                let codepoint =
                    u32::from_str_radix(codepoint, 16).expect("generated casefold codepoint");
                (
                    char::from_u32(codepoint).expect("generated scalar value"),
                    replacement,
                )
            })
            .collect()
    });
    let mut output = String::with_capacity(text.len());
    for ch in text.chars() {
        if let Some(replacement) = MAPPING.get(&ch) {
            output.push_str(replacement);
        } else {
            output.push(ch);
        }
    }
    output
}

const SITES: &[(&str, &[&str])] = &[
    ("gmail", &["mail.google.com", "gmail"]),
    (
        "outlook",
        &["outlook.live.com", "outlook.office.com", "outlook"],
    ),
    ("slack", &["slack.com", "slack"]),
    ("teams", &["teams.microsoft.com", "teams"]),
    ("whatsapp", &["web.whatsapp.com", "whatsapp"]),
    ("discord", &["discord.com", "discord"]),
    ("google_docs", &["docs.google.com/document", "google docs"]),
    ("notion", &["notion.so", "notion"]),
    ("chatgpt", &["chatgpt.com", "chatgpt"]),
    ("github", &["github.com", "github"]),
];

/// Parse the hostname and path components used by `urllib.parse.urlsplit` in
/// this classifier. Credentials/ports are excluded from the hostname; query
/// strings and fragments are excluded from the path. No network lookup occurs.
fn address_parts(address: &str) -> (String, String) {
    let cleaned: String = address
        .trim_start_matches(|ch: char| ch <= ' ')
        .chars()
        .filter(|ch| !matches!(ch, '\t' | '\r' | '\n'))
        .collect();
    let authority_and_path = cleaned
        .split_once("://")
        .map_or(cleaned.as_str(), |(_, remainder)| remainder);
    let authority_end = authority_and_path
        .find(['/', '?', '#'])
        .unwrap_or(authority_and_path.len());
    let authority = &authority_and_path[..authority_end];
    let host_port = authority
        .rsplit_once('@')
        .map_or(authority, |(_, host)| host);
    let host = if let Some(ipv6) = host_port.strip_prefix('[') {
        ipv6.split_once(']').map_or("", |(host, _)| host)
    } else {
        host_port
            .split_once(':')
            .map_or(host_port, |(host, _)| host)
    };
    let path = &authority_and_path[authority_end..];
    let path_end = path.find(['?', '#']).unwrap_or(path.len());
    (casefold(host), path[..path_end].to_owned())
}

pub fn classify(app: &str, title: &str, address: &str) -> (String, String) {
    let mut site = "";
    if !address.is_empty() {
        let (host, path) = address_parts(address);
        'sites: for (key, cues) in SITES {
            for cue in *cues {
                if !cue.contains('.') {
                    continue;
                }
                let (domain, required_path) = cue.split_once('/').unwrap_or((cue, ""));
                if (host == domain || host.ends_with(&format!(".{domain}")))
                    && (required_path.is_empty() || path.starts_with(&format!("/{required_path}")))
                {
                    site = key;
                    break 'sites;
                }
            }
        }
    } else {
        let title = casefold(title);
        if let Some((key, _)) = SITES
            .iter()
            .find(|(_, cues)| cues.iter().any(|cue| title.contains(cue)))
        {
            site = key;
        }
    }
    let process = casefold(app);
    let category = if matches!(site, "gmail" | "outlook")
        || matches!(process.as_str(), "outlook" | "olk" | "thunderbird")
    {
        "email"
    } else if matches!(site, "slack" | "teams")
        || matches!(process.as_str(), "slack" | "ms-teams" | "teams")
    {
        "work_chat"
    } else if matches!(site, "discord" | "whatsapp")
        || matches!(process.as_str(), "discord" | "whatsapp" | "telegram")
    {
        "personal_chat"
    } else if matches!(site, "google_docs" | "notion")
        || matches!(process.as_str(), "winword" | "notepad" | "code" | "cursor")
    {
        "document"
    } else {
        "other"
    };
    (site.to_owned(), category.to_owned())
}

pub fn vocabulary_scope(context: &Value) -> String {
    let site = context.get("site").and_then(Value::as_str).unwrap_or("");
    if !site.is_empty() {
        return site.to_owned();
    }
    let app = context.get("app").and_then(Value::as_str).unwrap_or("");
    if app.is_empty() {
        "unknown_app".to_owned()
    } else {
        casefold(app)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn address_wins_over_title_and_checks_host_boundaries() {
        assert_eq!(
            classify("chrome", "Budget", "mail.google.com/mail/u/0"),
            ("gmail".into(), "email".into())
        );
        for address in [
            "example.com/mail.google.com",
            "notgmail.example",
            "mail.google.com.evil.example",
        ] {
            assert_eq!(
                classify("chrome", "Gmail", address),
                ("".into(), "other".into())
            );
        }
        assert_eq!(
            classify("chrome", "", "https://user:pw@MAIL.GOOGLE.COM:443/mail?x=1"),
            ("gmail".into(), "email".into())
        );
        assert_eq!(
            classify("chrome", "", "docs.google.com/spreadsheets"),
            ("".into(), "other".into())
        );
        assert_eq!(
            classify("chrome", "", "docs.google.com/document/123"),
            ("google_docs".into(), "document".into())
        );
    }

    #[test]
    fn local_apps_and_scope_match_existing_behavior() {
        assert_eq!(
            classify("ms-teams", "", ""),
            ("".into(), "work_chat".into())
        );
        assert_eq!(
            classify("Chrome", "Gmail inbox", ""),
            ("gmail".into(), "email".into())
        );
        assert_eq!(
            vocabulary_scope(&json!({"app":"EDITOR","site":"gmail"})),
            "gmail"
        );
        assert_eq!(vocabulary_scope(&json!({"app":"Straße"})), "strasse");
        assert_eq!(vocabulary_scope(&json!({})), "unknown_app");
    }
}
