const INLINE_CHARS: [char; 6] = ['\\', '*', '_', '[', ']', '<'];

#[must_use]
pub(crate) fn description(text: &str) -> Option<String> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    Some(escape(trimmed))
}

#[must_use]
pub(crate) fn escape(text: &str) -> String {
    let dedented = dedent(text);
    let inline = escape_inline(&dedented);
    let block = escape_block(&inline);
    escape_backticks(&block)
}

fn dedent(text: &str) -> String {
    text.split('\n')
        .map(|line| line.trim_start_matches([' ', '\t']))
        .collect::<Vec<_>>()
        .join("\n")
}

fn escape_inline(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for character in text.chars() {
        if INLINE_CHARS.contains(&character) {
            out.push('\\');
        }
        out.push(character);
    }
    out
}

fn escape_block(text: &str) -> String {
    text.split('\n')
        .map(escape_line)
        .collect::<Vec<_>>()
        .join("\n")
}

fn escape_line(line: &str) -> String {
    if let Some(index) = ordered_marker_index(line) {
        let (head, tail) = line.split_at(index);
        return format!("{head}\\{tail}");
    }
    if marker_length(line).is_some() {
        return format!("\\{line}");
    }
    line.to_owned()
}

fn marker_length(line: &str) -> Option<usize> {
    let bytes = line.as_bytes();
    if bytes.first() == Some(&b'>') {
        return Some(1);
    }
    let hashes = bytes.iter().take_while(|byte| **byte == b'#').count();
    if (1..=6).contains(&hashes) && follows_space(bytes, hashes) {
        return Some(hashes);
    }
    if matches!(bytes.first(), Some(b'-' | b'+')) && follows_space(bytes, 1) {
        return Some(1);
    }
    if line.starts_with("~~~") {
        return Some(3);
    }
    is_delimiter_line(line).then_some(1)
}

fn ordered_marker_index(line: &str) -> Option<usize> {
    let bytes = line.as_bytes();
    let digits = bytes
        .iter()
        .take_while(|byte| byte.is_ascii_digit())
        .count();
    if (1..=9).contains(&digits)
        && matches!(bytes.get(digits), Some(b'.' | b')'))
        && follows_space(bytes, digits + 1)
    {
        return Some(digits);
    }
    None
}

fn follows_space(bytes: &[u8], index: usize) -> bool {
    match bytes.get(index) {
        None => true,
        Some(byte) => byte.is_ascii_whitespace(),
    }
}

fn is_delimiter_line(line: &str) -> bool {
    let mut characters = line.chars();
    match characters.next() {
        Some('-' | '=' | ':' | '|' | '~') => {}
        _ => return false,
    }
    line.chars()
        .all(|character| matches!(character, '-' | '=' | ':' | '|' | '~' | ' ' | '\t'))
}

fn escape_backticks(text: &str) -> String {
    let characters: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    for (index, character) in characters.iter().enumerate() {
        if *character == '`'
            && characters
                .get(index + 1..)
                .is_some_and(|rest| rest.contains(&'`'))
        {
            out.push('\\');
        }
        out.push(*character);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_text_is_kept_and_trimmed() {
        assert_eq!(description("  hello  "), Some("hello".to_owned()));
        assert_eq!(description("   "), None);
        assert_eq!(description(""), None);
    }

    #[test]
    fn inline_syntax_is_escaped() {
        assert_eq!(escape("a*b_c[d]<e>"), "a\\*b\\_c\\[d\\]\\<e>");
        assert_eq!(escape("a\\b"), "a\\\\b");
    }

    #[test]
    fn indentation_is_removed() {
        assert_eq!(escape("    one\n\ttwo"), "one\ntwo");
    }

    #[test]
    fn block_markers_are_escaped_at_line_start_only() {
        assert_eq!(escape("# heading"), "\\# heading");
        assert_eq!(escape("- item"), "\\- item");
        assert_eq!(escape("> quote"), "\\> quote");
        assert_eq!(escape("~~~"), "\\~~~");
        assert_eq!(escape("---"), "\\---");
        assert_eq!(escape("1. one"), "1\\. one");
        assert_eq!(escape("a # b"), "a # b");
        assert_eq!(escape("#hashtag"), "#hashtag");
    }

    #[test]
    fn backticks_are_escaped_only_when_they_can_pair() {
        assert_eq!(escape("single ` tick"), "single ` tick");
        assert_eq!(escape("a `code` b"), "a \\`code` b");
    }
}
