const INLINE_CHARS: &[char] = &['\\', '*', '_', '[', ']', '<'];
const SETEXT_CHARS: &[char] = &['-', '=', ':', '|', '~'];

pub(crate) fn escape_markdown(text: &str) -> String {
    let syntax = escape_syntax(text);
    escape_backticks(&syntax)
}

fn escape_syntax(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for (index, line) in text.split('\n').enumerate() {
        if index > 0 {
            out.push('\n');
        }
        let trimmed = line.trim_start_matches([' ', '\t']);
        let mut escaped = String::with_capacity(trimmed.len());
        for ch in trimmed.chars() {
            if INLINE_CHARS.contains(&ch) {
                escaped.push('\\');
            }
            escaped.push(ch);
        }
        out.push_str(&escape_block(&escaped));
    }
    out
}

fn escape_block(line: &str) -> String {
    let mut chars = line.chars();
    let Some(first) = chars.next() else {
        return String::new();
    };
    let rest: String = chars.collect();
    let escape = || format!("\\{line}");
    if first == '>' {
        return escape();
    }
    if first == '#' {
        let hashes = line.chars().take_while(|ch| *ch == '#').take(6).count();
        let next = line.chars().nth(hashes);
        if next.is_none_or(|ch| ch.is_ascii_whitespace()) {
            return escape();
        }
    }
    if matches!(first, '-' | '+')
        && rest
            .chars()
            .next()
            .is_none_or(|ch| ch.is_ascii_whitespace())
    {
        return escape();
    }
    if line.starts_with("~~~") {
        return escape();
    }
    let all_setext = line
        .chars()
        .all(|ch| SETEXT_CHARS.contains(&ch) || ch == ' ' || ch == '\t');
    if all_setext {
        return escape();
    }
    if let Some(escaped) = escape_ordered_item(line) {
        return escaped;
    }
    line.to_owned()
}

fn escape_ordered_item(line: &str) -> Option<String> {
    let digits = line.chars().take_while(char::is_ascii_digit).count();
    if digits == 0 || digits > 9 {
        return None;
    }
    let marker = line.chars().nth(digits)?;
    if marker != '.' && marker != ')' {
        return None;
    }
    let following = line.chars().nth(digits + 1);
    if following.is_some_and(|ch| !ch.is_ascii_whitespace()) {
        return None;
    }
    Some(format!("{}\\{}", &line[..digits], &line[digits..]))
}

fn escape_backticks(text: &str) -> String {
    let Some(last) = text.rfind('`') else {
        return text.to_owned();
    };
    let mut out = String::with_capacity(text.len());
    for (index, ch) in text.char_indices() {
        if ch == '`' && index < last {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::escape_markdown;

    #[test]
    fn drops_indentation() {
        assert_eq!(escape_markdown("  one\n\t\ttwo"), "one\ntwo");
    }

    #[test]
    fn escapes_inline_syntax() {
        assert_eq!(
            escape_markdown("*bold* [link] <tag> a_b"),
            "\\*bold\\* \\[link\\] \\<tag> a\\_b"
        );
    }

    #[test]
    fn escapes_block_starts() {
        assert_eq!(escape_markdown("> quote"), "\\> quote");
        assert_eq!(escape_markdown("## heading"), "\\## heading");
        assert_eq!(escape_markdown("- item"), "\\- item");
        assert_eq!(escape_markdown("+ item"), "\\+ item");
        assert_eq!(escape_markdown("~~~"), "\\~~~");
        assert_eq!(escape_markdown("---"), "\\---");
        assert_eq!(escape_markdown("=== "), "\\=== ");
    }

    #[test]
    fn escapes_ordered_list_markers_but_not_sentences() {
        assert_eq!(escape_markdown("1. first"), "1\\. first");
        assert_eq!(escape_markdown("12) twelfth"), "12\\) twelfth");
        assert_eq!(
            escape_markdown("waited until 18. Geburtstag"),
            "waited until 18. Geburtstag"
        );
        assert_eq!(escape_markdown("1234567890. x"), "1234567890. x");
    }

    #[test]
    fn escapes_every_backtick_that_could_pair() {
        assert_eq!(escape_markdown("a `b` c"), "a \\`b` c");
        assert_eq!(escape_markdown("a `b"), "a `b");
        assert_eq!(escape_markdown("`a` and `b`"), "\\`a\\` and \\`b`");
    }

    #[test]
    fn heading_needs_hash_run_under_six_with_space() {
        assert_eq!(escape_markdown("####### x"), "####### x");
        assert_eq!(escape_markdown("#######"), "#######");
    }
}
