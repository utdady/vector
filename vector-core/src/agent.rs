//! Self-reported agent names: sanitize, match, and the default display label.
//! The match key stays stable when the user later renames an agent.

/// Longest stored display name, in Unicode scalar values.
pub const NAME_MAX: usize = 32;
/// Pill text shows at most this many characters of the display name.
pub const PILL_NAME_MAX: usize = 16;

const COLORS: [&str; 6] = ["#C8F04B", "#4FC3B5", "#E8B04A", "#E08BC0", "#6FB6F2", "#9CD06A"];

/// Default swatch for the Nth agent (0-based), cycling the palette.
pub fn default_color(index: usize) -> &'static str {
    COLORS[index % COLORS.len()]
}

/// `#RRGGBB`, case-insensitive. Returns the canonical uppercase form.
pub fn parse_color(raw: &str) -> Option<String> {
    let s = raw.trim();
    let hex = s.strip_prefix('#')?;
    if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    Some(format!("#{}", hex.to_ascii_uppercase()))
}

/// Stable identity and the name shown on first write.
/// Known clients collapse to one key (`codex-mcp-client` and `Codex` are the same agent).
pub fn identity(raw: &str) -> Option<(String, String)> {
    let display = sanitize_agent_name(raw)?;
    let key = display.to_lowercase();
    if let Some((canon, label)) = known(&key) {
        return Some((canon.to_string(), label.to_string()));
    }
    Some((key, display))
}

/// Display name only, or `None` when nothing usable remains.
pub fn sanitize_agent_name(raw: &str) -> Option<String> {
    let mut out = String::new();
    let mut pending_space = false;
    for c in raw.chars() {
        // Invisible marks are removed. They are not word breaks.
        if is_invisible(c) {
            continue;
        }
        if is_dropped(c) {
            pending_space = !out.is_empty();
            continue;
        }
        if c.is_whitespace() {
            pending_space = !out.is_empty();
            continue;
        }
        if pending_space {
            out.push(' ');
            pending_space = false;
        }
        out.push(c);
    }
    let capped = cap_chars(&out, NAME_MAX);
    let trimmed = capped.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

/// `via Name`, truncated for the task row. `truncated` means the tooltip should show the full name.
pub fn pill_label(display: &str) -> (String, bool) {
    let chars: Vec<char> = display.chars().collect();
    if chars.len() <= PILL_NAME_MAX {
        return (format!("via {display}"), false);
    }
    let short = cap_chars(display, PILL_NAME_MAX);
    (format!("via {short}…"), true)
}

fn known(key: &str) -> Option<(&'static str, &'static str)> {
    // Client ids such as `cursor-vscode` and `codex-mcp-client` share the product name.
    if key == "cursor" || key.starts_with("cursor-") {
        return Some(("cursor", "Cursor"));
    }
    if key == "codex" || key.starts_with("codex-") {
        return Some(("codex", "Codex"));
    }
    match key {
        "claude" | "claude desktop" | "claude-desktop" | "claude.ai" | "claude-ai" => Some(("claude", "Claude")),
        "claude code" | "claude-code" | "claude_code" => Some(("claude-code", "Claude Code")),
        "muse" => Some(("muse", "Muse")),
        _ => None,
    }
}

fn is_dropped(c: char) -> bool {
    c.is_control()
        || matches!(
            c,
            '`' | '*' | '_' | '[' | ']' | '(' | ')' | '#' | '+' | '!' | '|' | '<' | '>' | '\\' | '{' | '}' | '"' | '\''
        )
        || is_invisible(c)
}

fn is_invisible(c: char) -> bool {
    matches!(
        c,
        '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' | '\u{FEFF}'
    )
}

fn is_combining(c: char) -> bool {
    matches!(
        c,
        '\u{0300}'..='\u{036F}'
            | '\u{1AB0}'..='\u{1AFF}'
            | '\u{1DC0}'..='\u{1DFF}'
            | '\u{20D0}'..='\u{20FF}'
            | '\u{FE20}'..='\u{FE2F}'
    )
}

fn cap_chars(s: &str, max: usize) -> String {
    let chars: Vec<char> = s.chars().collect();
    if chars.len() <= max {
        return s.to_string();
    }
    let mut end = max;
    // If the cut lands on a combining mark, drop that mark and its base.
    if chars.get(end).is_some_and(|c| is_combining(*c)) {
        while end > 0 && is_combining(chars[end - 1]) {
            end -= 1;
        }
        end = end.saturating_sub(1);
    }
    chars[..end].iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_clients_share_a_match_key() {
        assert_eq!(identity("codex-mcp-client"), Some(("codex".into(), "Codex".into())));
        assert_eq!(identity("Codex"), Some(("codex".into(), "Codex".into())));
        assert_eq!(identity("Claude Code"), Some(("claude-code".into(), "Claude Code".into())));
        assert_eq!(identity("cursor"), Some(("cursor".into(), "Cursor".into())));
        assert_eq!(identity("cursor-vscode"), Some(("cursor".into(), "Cursor".into())));
        assert_eq!(identity("codex-cli"), Some(("codex".into(), "Codex".into())));
        assert_eq!(identity("claude-ai"), Some(("claude".into(), "Claude".into())));
    }

    #[test]
    fn sanitize_drops_invisibles_and_keeps_custom_names() {
        assert_eq!(sanitize_agent_name("A\u{200B}B").as_deref(), Some("AB"));
        assert_eq!(sanitize_agent_name("  My   Bot  ").as_deref(), Some("My Bot"));
        assert_eq!(sanitize_agent_name("desk*bot").as_deref(), Some("desk bot"));
        assert_eq!(identity("Research assistant"), Some(("research assistant".into(), "Research assistant".into())));
        let long = "n".repeat(NAME_MAX + 4);
        assert_eq!(sanitize_agent_name(&long).unwrap().chars().count(), NAME_MAX);
    }

    #[test]
    fn custom_names_keep_their_own_key() {
        assert_eq!(identity("  My Bot  "), Some(("my bot".into(), "My Bot".into())));
        assert_eq!(identity("***"), None);
        assert_eq!(identity("   "), None);
    }

    #[test]
    fn color_and_pill_truncation() {
        assert_eq!(parse_color("#c8f04b").as_deref(), Some("#C8F04B"));
        assert!(parse_color("red").is_none());
        let (label, cut) = pill_label("Research assistant");
        assert!(cut);
        assert!(label.starts_with("via "));
        assert!(label.ends_with('…'));
    }
}
