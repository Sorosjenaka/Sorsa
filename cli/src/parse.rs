const RESERVED: &[&str] = &[
    "home",
    "explore",
    "notifications",
    "messages",
    "bookmarks",
    "lists",
    "settings",
    "search",
    "compose",
    "login",
    "signup",
    "i",
    "intent",
    "tos",
    "privacy",
];

fn is_handle_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

fn is_valid_handle(candidate: &str) -> bool {
    let len = candidate.len();
    (1..=15).contains(&len) && candidate.chars().all(is_handle_char)
}

pub fn normalize_handle(value: &str) -> Option<String> {
    let mut candidate = value.trim();
    if candidate.is_empty() {
        return None;
    }
    if let Some(rest) = candidate
        .strip_prefix("https://")
        .or_else(|| candidate.strip_prefix("http://"))
    {
        let host_and_path = rest.strip_prefix("www.").unwrap_or(rest);
        let path = if let Some(p) = host_and_path.strip_prefix("x.com/") {
            p
        } else {
            host_and_path.strip_prefix("twitter.com/")?
        };
        candidate = path.split(['/', '?', '#']).next().unwrap_or("");
    }
    let candidate = candidate.trim_start_matches('@');
    let candidate = candidate
        .split(['/', '?', '#', ' '])
        .next()
        .unwrap_or("")
        .trim();
    if !is_valid_handle(candidate) {
        return None;
    }
    if RESERVED
        .iter()
        .any(|item| item.eq_ignore_ascii_case(candidate))
    {
        return None;
    }
    Some(candidate.to_string())
}

pub fn handle_key(value: &str) -> Option<String> {
    normalize_handle(value).map(|handle| handle.to_ascii_lowercase())
}

fn first_at_handle(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'@' {
            let start = i + 1;
            let mut end = start;
            while end < bytes.len() && is_handle_char(bytes[end] as char) {
                end += 1;
            }
            if end > start && end - start <= 15 {
                let after_ok = end == bytes.len() || !is_handle_char(bytes[end] as char);
                if after_ok {
                    return normalize_handle(&text[start..end]);
                }
            }
        }
        i += 1;
    }
    None
}

fn numbered_handle(text: &str) -> Option<String> {
    let mut rest = text.trim();
    let mut chars = rest.chars();
    if chars.next().is_some_and(|c| c.is_ascii_digit()) {
        rest = rest.trim_start_matches(|c: char| c.is_ascii_digit());
        rest = rest.trim_start_matches(['.', ')', ']']);
        rest = rest.trim_start();
    }
    let token = rest
        .split(|c: char| c.is_whitespace() || c == '|' || c == ',')
        .next()
        .unwrap_or("");
    normalize_handle(token)
}

/// Parse a txt/csv/export line into a handle.
/// Accepts `@name`, bare names, CSV first column, and lines like
/// `1. @roham | Score 2704 | X: ... | Sorsa: ...`.
pub fn parse_handle_line(line: &str) -> Option<String> {
    let trimmed = line.trim();
    if trimmed.is_empty() || trimmed.starts_with('#') {
        return None;
    }
    let header = trimmed
        .split(',')
        .next()
        .unwrap_or(trimmed)
        .trim()
        .trim_matches('"');
    if header.eq_ignore_ascii_case("handle")
        || header.eq_ignore_ascii_case("username")
        || header.eq_ignore_ascii_case("screen_name")
    {
        return None;
    }
    if let Some(handle) = normalize_handle(header) {
        return Some(handle);
    }
    if let Some(handle) = numbered_handle(trimmed) {
        return Some(handle);
    }
    first_at_handle(trimmed)
}

pub fn parse_handles_from_text(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for line in text.lines() {
        if let Some(handle) = parse_handle_line(line) {
            let key = handle.to_ascii_lowercase();
            if seen.insert(key) {
                out.push(handle);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_export_lines_and_csv() {
        assert_eq!(
            parse_handle_line("1. @roham | Score 2704 | X: https://x.com/roham | Sorsa: https://app.sorsa.io/profile/roham"),
            Some("roham".into())
        );
        assert_eq!(
            parse_handle_line("@VitalikButerin"),
            Some("VitalikButerin".into())
        );
        assert_eq!(
            parse_handle_line("lookonchain,2374"),
            Some("lookonchain".into())
        );
        assert_eq!(parse_handle_line("handle,score"), None);
        assert_eq!(parse_handle_line("# comment"), None);
        assert_eq!(
            parse_handle_line("https://x.com/KaiaChain"),
            Some("KaiaChain".into())
        );
        assert_eq!(
            parse_handle_line("alice,mentioned @bob"),
            Some("alice".into())
        );
        assert_eq!(
            parse_handle_line("\"carol\",note about @dave"),
            Some("carol".into())
        );
        assert_eq!(
            parse_handles_from_text("alice\r\nbob\r\n"),
            vec!["alice".to_string(), "bob".to_string()]
        );
    }

    #[test]
    fn rejects_reserved_and_invalid() {
        assert_eq!(normalize_handle("home"), None);
        assert_eq!(normalize_handle("this_handle_is_too_long"), None);
        assert_eq!(normalize_handle(""), None);
    }
}
