const INLINE: &[char] = &['\\', '*', '_', '[', ']', '<'];
const SETEXT: &[char] = &['-', '=', ':', '|', '~'];

pub(crate) fn build_description(text: &str) -> Option<String> {
    let escaped = escape_markdown(text.trim());
    if escaped.trim().is_empty() {
        None
    } else {
        Some(escaped)
    }
}

pub(crate) fn escape_markdown(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for (index, line) in text.split('\n').enumerate() {
        if index > 0 {
            out.push('\n');
        }
        out.push_str(&escape_line(line));
    }
    escape_paired_backticks(&out)
}

fn escape_line(line: &str) -> String {
    let stripped = line.trim_start_matches([' ', '\t']);
    escape_block_start(&escape_inline(stripped))
}

fn escape_inline(text: &str) -> String {
    text.chars()
        .fold(String::with_capacity(text.len()), |mut out, c| {
            if INLINE.contains(&c) {
                out.push('\\');
            }
            out.push(c);
            out
        })
}

fn escape_block_start(line: &str) -> String {
    if line.starts_with('>') || line.starts_with("~~~") || is_setext_line(line) {
        return format!("\\{line}");
    }
    let hashes = line.chars().take_while(|c| *c == '#').count();
    if (1..=6).contains(&hashes) && starts_a_new_block(&line[hashes..]) {
        return format!("\\{line}");
    }
    if let Some(rest) = line.strip_prefix(['-', '+'])
        && starts_a_new_block(rest)
    {
        return format!("\\{line}");
    }
    escape_ordered_marker(line).unwrap_or_else(|| line.to_owned())
}

fn starts_a_new_block(rest: &str) -> bool {
    rest.chars().next().is_none_or(char::is_whitespace)
}

fn is_setext_line(line: &str) -> bool {
    line.starts_with(SETEXT)
        && line
            .chars()
            .all(|c| SETEXT.contains(&c) || c == ' ' || c == '\t')
}

fn escape_ordered_marker(line: &str) -> Option<String> {
    let digits = line.chars().take_while(char::is_ascii_digit).count();
    if digits == 0 || digits > 9 {
        return None;
    }
    let rest = &line[digits..];
    let punctuation = rest.chars().next()?;
    if punctuation != '.' && punctuation != ')' || !starts_a_new_block(&rest[1..]) {
        return None;
    }
    Some(format!("{}\\{}", &line[..digits], rest))
}

fn escape_paired_backticks(text: &str) -> String {
    let total = text.matches('`').count();
    if total < 2 {
        return text.to_owned();
    }
    let mut seen = 0;
    let mut out = String::with_capacity(text.len() + total);
    for c in text.chars() {
        if c == '`' {
            seen += 1;
            if seen < total {
                out.push('\\');
            }
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_text_is_left_alone() {
        assert_eq!(
            build_description("One panel jokes, daily.").as_deref(),
            Some("One panel jokes, daily.")
        );
        assert_eq!(build_description("   "), None);
    }

    #[test]
    fn markdown_syntax_is_escaped() {
        assert_eq!(escape_markdown("*bold* [link]"), "\\*bold\\* \\[link\\]");
        assert_eq!(escape_markdown("# Heading"), "\\# Heading");
        assert_eq!(escape_markdown("- item"), "\\- item");
        assert_eq!(escape_markdown("1. item"), "1\\. item");
        assert_eq!(escape_markdown("    indented"), "indented");
        assert_eq!(escape_markdown("---"), "\\---");
        assert_eq!(escape_markdown("a `b` c `d"), "a \\`b\\` c `d");
    }
}
