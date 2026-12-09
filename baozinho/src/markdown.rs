use std::collections::HashSet;
use std::sync::LazyLock;

use regex::Regex;

static INDENT: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"(?mR)^[ \t]+").ok());
static INLINE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"[\\*_\[\]<]").ok());
static BLOCK: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(r"(?mR)^(?:>|(?:#{1,6}|[-+])(?:[ \t\r\n\x0B\x0C]|$)|~{3}|[-=:|~][-=:|~ \t]*$)").ok()
});
static ORDERED: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?mR)^([0-9]{1,9})([.)])([ \t\r\n\x0B\x0C]|$)").ok());

fn escape(input: &str) -> String {
    let mut escaped = input.to_owned();
    for (pattern, replacement) in [
        (&INDENT, ""),
        (&INLINE, r"\$0"),
        (&BLOCK, r"\$0"),
        (&ORDERED, r"$1\$2$3"),
    ] {
        if let Some(regex) = pattern.as_ref() {
            escaped = regex.replace_all(&escaped, replacement).into_owned();
        }
    }
    let mut remaining_ticks = escaped.matches('`').count();
    let mut result = String::with_capacity(escaped.len());
    for ch in escaped.chars() {
        if ch == '`' {
            remaining_ticks -= 1;
            if remaining_ticks > 0 {
                result.push('\\');
            }
        }
        result.push(ch);
    }
    result
}

pub(crate) fn description(
    synopsis: Option<&str>,
    alternative_titles: Option<&str>,
) -> Option<String> {
    let mut result = synopsis.map(str::trim).map_or_default(escape);
    let mut seen = HashSet::new();
    let mut titles = alternative_titles
        .unwrap_or_default()
        .split('|')
        .map(str::trim)
        .filter(|title| !title.is_empty() && seen.insert(*title))
        .peekable();
    if titles.peek().is_some() {
        if !result.is_empty() {
            result.push_str("\n\n");
        }
        result.push_str("**Nomes alternativos:**");
        for title in titles {
            result.push_str("\n- ");
            result.push_str(&escape(title));
        }
    }
    (!result.is_empty()).then_some(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_plain_text_and_distinct_alternative_titles() {
        assert_eq!(
            description(Some(" # Head\n  1) [a] `b` "), Some(" x | | x | y* ")).as_deref(),
            Some("\\# Head\n1\\) \\[a\\] \\`b`\n\n**Nomes alternativos:**\n- x\n- y\\*")
        );
        assert_eq!(description(Some(" "), Some(" | ")), None);
    }
}
