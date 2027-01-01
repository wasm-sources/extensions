pub(crate) fn escape_markdown(input: &str) -> String {
    escape_markdown_backticks(&escape_markdown_syntax(input))
}

#[must_use]
pub(crate) fn description(text: &str) -> Option<String> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    Some(escape_markdown(trimmed))
}

fn escape_markdown_syntax(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for (idx, line) in input.split('\n').enumerate() {
        if idx > 0 {
            out.push('\n');
        }
        let trimmed = line.trim_start_matches([' ', '\t']);
        let escaped_inline = escape_inline(trimmed);
        out.push_str(&escape_block_start(&escaped_inline));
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

fn escape_block_start(line: &str) -> String {
    if line.is_empty() {
        return String::new();
    }
    if line.starts_with('>') || line.starts_with("~~~") {
        return format!("\\{line}");
    }
    let hashes = line.bytes().take_while(|&byte| byte == b'#').count();
    if (1..=6).contains(&hashes) {
        let rest = &line[hashes..];
        if rest.is_empty() || rest.starts_with(char::is_whitespace) {
            return format!("\\{line}");
        }
    }
    if (line.starts_with('-') || line.starts_with('+'))
        && (line.len() == 1
            || line
                .get(1..)
                .is_some_and(|rest| rest.starts_with(char::is_whitespace)))
    {
        return format!("\\{line}");
    }
    if matches!(
        line.as_bytes().first(),
        Some(b'-' | b'=' | b':' | b'|' | b'~')
    ) && line
        .bytes()
        .all(|byte| matches!(byte, b'-' | b'=' | b':' | b'|' | b'~' | b' ' | b'\t'))
    {
        return format!("\\{line}");
    }
    let digits = line.bytes().take_while(u8::is_ascii_digit).count();
    if (1..=9).contains(&digits)
        && let Some((prefix, suffix)) = line.split_at_checked(digits)
        && let Some(rest) = suffix.strip_prefix(['.', ')'])
        && (rest.is_empty() || rest.starts_with(char::is_whitespace))
    {
        return format!("{prefix}\\{suffix}");
    }
    line.to_owned()
}

fn escape_markdown_backticks(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let chars: Vec<char> = input.chars().collect();
    for (idx, &ch) in chars.iter().enumerate() {
        if ch == '`' && chars.get(idx + 1..).is_some_and(|rest| rest.contains(&'`')) {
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
    fn escapes_markdown_syntax_and_block_starts() {
        assert_eq!(escape_markdown("a*b_[c]"), "a\\*b\\_\\[c\\]");
        assert_eq!(escape_markdown("# title"), "\\# title");
        assert_eq!(escape_markdown("  indented"), "indented");
        assert_eq!(escape_markdown("1. one"), "1\\. one");
        assert_eq!(escape_markdown("---"), "\\---");
    }

    #[test]
    fn descriptions_are_trimmed_and_escaped() {
        assert_eq!(
            description("  Line one\n\nRelated: [JP]  ").as_deref(),
            Some("Line one\n\nRelated: \\[JP\\]")
        );
        assert_eq!(description("   "), None);
        assert_eq!(description(""), None);
    }
}
