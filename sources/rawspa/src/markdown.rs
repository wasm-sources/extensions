use std::collections::HashSet;

pub(crate) fn build_description(
    description: Option<&str>,
    alt_names: Option<&str>,
) -> Option<String> {
    let mut sections = Vec::new();
    if let Some(desc) = description.map(str::trim).filter(|s| !s.is_empty()) {
        let escaped = escape_markdown(desc);
        if !escaped.trim().is_empty() {
            sections.push(escaped);
        }
    }
    if let Some(alt_section) = build_alt_titles(alt_names.unwrap_or_default()) {
        sections.push(alt_section);
    }
    if sections.is_empty() {
        None
    } else {
        Some(sections.join("\n\n"))
    }
}

fn build_alt_titles(raw: &str) -> Option<String> {
    let mut seen = HashSet::new();
    let mut items = Vec::new();
    for part in raw.split([',', ';']) {
        let trimmed = part.trim();
        if trimmed.is_empty() || !seen.insert(trimmed) {
            continue;
        }
        let escaped = escape_markdown(trimmed);
        if !escaped.trim().is_empty() {
            items.push(escaped);
        }
    }
    if items.is_empty() {
        return None;
    }
    let mut out = String::from("**Alternative Names:**");
    for item in items {
        out.push_str("\n- ");
        out.push_str(&item);
    }
    Some(out)
}

#[must_use]
pub(crate) fn escape_markdown(input: &str) -> String {
    let syntax = escape_markdown_syntax(input);
    escape_markdown_backticks(&syntax)
}

fn escape_markdown_syntax(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for (index, line) in input.split('\n').enumerate() {
        if index > 0 {
            out.push('\n');
        }
        let stripped = line.trim_start_matches([' ', '\t']);
        let inline = escape_inline(stripped);
        escape_block_prefix(&inline, &mut out);
    }
    out
}

fn escape_inline(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    for ch in line.chars() {
        if matches!(ch, '\\' | '*' | '_' | '[' | ']' | '<') {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

fn escape_block_prefix(line: &str, out: &mut String) {
    if line.starts_with('>') || line.starts_with("~~~") {
        out.push('\\');
        out.push_str(line);
        return;
    }
    if is_heading_prefix(line) || is_list_marker(line) || is_rule_or_table_line(line) {
        out.push('\\');
        out.push_str(line);
        return;
    }
    if let Some(pos) = ordered_list_punct_pos(line) {
        out.push_str(&line[..pos]);
        out.push('\\');
        out.push_str(&line[pos..]);
        return;
    }
    out.push_str(line);
}

fn is_heading_prefix(line: &str) -> bool {
    let hashes = line.bytes().take_while(|&b| b == b'#').count();
    if !(1..=6).contains(&hashes) {
        return false;
    }
    line[hashes..]
        .chars()
        .next()
        .is_none_or(char::is_whitespace)
}

fn is_list_marker(line: &str) -> bool {
    let Some(rest) = line.strip_prefix(['-', '+']) else {
        return false;
    };
    rest.chars().next().is_none_or(char::is_whitespace)
}

fn is_rule_or_table_line(line: &str) -> bool {
    let mut chars = line.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !matches!(first, '-' | '=' | ':' | '|' | '~') {
        return false;
    }
    chars.all(|c| matches!(c, '-' | '=' | ':' | '|' | '~' | ' ' | '\t'))
}

fn ordered_list_punct_pos(line: &str) -> Option<usize> {
    let digits = line.bytes().take_while(u8::is_ascii_digit).count();
    if !(1..=9).contains(&digits) {
        return None;
    }
    let rest = &line[digits..];
    let after = rest.strip_prefix(['.', ')'])?;
    after
        .chars()
        .next()
        .is_none_or(char::is_whitespace)
        .then_some(digits)
}

fn escape_markdown_backticks(input: &str) -> String {
    let Some(last_tick) = input.rfind('`') else {
        return input.to_owned();
    };
    let mut out = String::with_capacity(input.len() + 4);
    for (idx, ch) in input.char_indices() {
        if ch == '`' && idx < last_tick {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes_inline_and_block_markdown() {
        assert_eq!(escape_markdown("  *hello* [a]"), "\\*hello\\* \\[a\\]");
        assert_eq!(escape_markdown("# Title\n> quote"), "\\# Title\n\\> quote");
        assert_eq!(
            escape_markdown("- item\n1. first\n2) second"),
            "\\- item\n1\\. first\n2\\) second"
        );
        assert_eq!(escape_markdown("~~~code"), "\\~~~code");
        assert_eq!(escape_markdown("---"), "\\---");
        assert_eq!(escape_markdown("a `b` c"), "a \\`b` c");
        assert_eq!(escape_markdown("a `b"), "a `b");
    }

    #[test]
    fn builds_description_and_alt_titles() {
        let built = build_description(Some("  Synopsis  "), Some("Alt 1, Alt 2; Alt 1, ")).unwrap();
        assert_eq!(
            built,
            "Synopsis\n\n**Alternative Names:**\n- Alt 1\n- Alt 2"
        );
        assert_eq!(build_description(None, None), None);
        assert_eq!(build_description(Some("   "), Some(" , ; ")), None);
    }
}
