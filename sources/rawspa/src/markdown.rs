pub(crate) fn build_description(description: Option<&str>) -> Option<String> {
    let desc = description.map(str::trim).filter(|s| !s.is_empty())?;
    let escaped = escape_markdown(desc);
    (!escaped.trim().is_empty()).then_some(escaped)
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
    fn builds_description() {
        let built = build_description(Some("  Synopsis  ")).unwrap();
        assert_eq!(built, "Synopsis");
        assert_eq!(build_description(None), None);
        assert_eq!(build_description(Some("   ")), None);
    }
}
