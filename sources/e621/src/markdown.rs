const INLINE_SPECIAL: [char; 6] = ['\\', '*', '_', '[', ']', '<'];

fn strip_line_indent(raw: &str) -> String {
    raw.split('\n')
        .map(|line| line.trim_start_matches([' ', '\t']))
        .collect::<Vec<_>>()
        .join("\n")
}

fn escape_inline(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        if INLINE_SPECIAL.contains(&ch) {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

fn is_setext_underline(line: &str) -> bool {
    !line.is_empty() && line.chars().all(|ch| "-=:|~ \t".contains(ch))
}

fn block_marker_len(line: &str) -> Option<usize> {
    let first = line.chars().next()?;
    let rest = &line[first.len_utf8()..];
    let followed_by_boundary = rest.is_empty() || rest.starts_with([' ', '\t']);
    match first {
        '>' | '-' | '+' if followed_by_boundary => Some(1),
        '#' => {
            let hashes = line.chars().take_while(|ch| *ch == '#').count();
            let after = &line[hashes..];
            (hashes <= 6 && (after.is_empty() || after.starts_with([' ', '\t']))).then_some(1)
        }
        _ if line.starts_with("~~~") => Some(1),
        _ if is_setext_underline(line) => Some(1),
        _ => None,
    }
}

fn escape_block(raw: &str) -> String {
    raw.split('\n')
        .map(|line| {
            let digits = line.chars().take_while(char::is_ascii_digit).count();
            if (1..=9).contains(&digits)
                && let Some(marker @ ('.' | ')')) = line[digits..].chars().next()
                && {
                    let after = &line[digits + marker.len_utf8()..];
                    after.is_empty() || after.starts_with([' ', '\t'])
                }
            {
                return format!("{}\\{}", &line[..digits], &line[digits..]);
            }
            match block_marker_len(line) {
                Some(_) => format!("\\{line}"),
                None => line.to_owned(),
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn escape_backticks(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for (index, ch) in raw.char_indices() {
        if ch == '`' && raw[index + 1..].contains('`') {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

#[must_use]
pub(crate) fn escape_markdown(raw: &str) -> String {
    let without_indent = strip_line_indent(raw);
    let inline = escape_inline(&without_indent);
    let block = escape_block(&inline);
    escape_backticks(&block)
}

#[must_use]
pub(crate) fn description(raw: Option<&str>) -> Option<String> {
    let text = raw?.trim();
    if text.is_empty() {
        return None;
    }
    Some(escape_markdown(text))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes_markdown_syntax() {
        assert_eq!(
            escape_markdown("*bold* [link] <tag>"),
            "\\*bold\\* \\[link\\] \\<tag>"
        );
        assert_eq!(escape_markdown("  indented\n\ttab"), "indented\ntab");
        assert_eq!(
            escape_markdown("# heading\n- item\n1. numbered"),
            "\\# heading\n\\- item\n1\\. numbered"
        );
        assert_eq!(escape_markdown("a\\b"), "a\\\\b");
    }

    #[test]
    fn keeps_a_lone_backtick_and_escapes_paired_ones() {
        assert_eq!(escape_markdown("a ` b"), "a ` b");
        assert_eq!(escape_markdown("a `b` c"), "a \\`b` c");
    }

    #[test]
    fn skips_blank_descriptions() {
        assert_eq!(description(Some("  ")), None);
        assert_eq!(description(None), None);
        assert_eq!(description(Some(" hi ")), Some("hi".to_owned()));
    }
}
