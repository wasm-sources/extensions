const INLINE_CHARS: [char; 6] = ['\\', '*', '_', '[', ']', '<'];

#[must_use]
pub(crate) fn escape(text: &str) -> String {
    let unindented: Vec<&str> = text
        .split('\n')
        .map(|line| line.trim_start_matches([' ', '\t']))
        .collect();
    let joined = unindented.join("\n");
    let inline: String = joined
        .chars()
        .fold(String::with_capacity(joined.len()), |mut out, ch| {
            if INLINE_CHARS.contains(&ch) {
                out.push('\\');
            }
            out.push(ch);
            out
        });
    let blocks: Vec<String> = inline.split('\n').map(escape_block).collect();
    let blocked = blocks.join("\n");
    escape_backticks(&blocked)
}

fn escape_block(line: &str) -> String {
    let mut chars = line.chars();
    let Some(first) = chars.next() else {
        return String::new();
    };
    let escape = match first {
        '>' => true,
        '#' => {
            line.chars().take_while(|ch| *ch == '#').count() <= 6 && is_marker_end(chars.as_str())
        }
        '-' | '+' => is_marker_end(chars.as_str()),
        '~' => line.starts_with("~~~"),
        '=' | ':' | '|' => line
            .chars()
            .all(|ch| matches!(ch, '=' | ':' | '|' | '~' | '-' | ' ' | '\t')),
        _ => false,
    };
    if escape {
        format!("\\{line}")
    } else {
        line.to_owned()
    }
}

fn is_marker_end(rest: &str) -> bool {
    rest.is_empty() || rest.starts_with([' ', '\t'])
}

fn escape_backticks(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for (index, ch) in text.char_indices() {
        if ch == '`' && text[index + 1..].contains('`') {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

#[must_use]
pub(crate) fn description(text: Option<&str>, publisher: Option<&str>) -> Option<String> {
    let mut sections: Vec<String> = Vec::new();
    if let Some(text) = text.map(str::trim).filter(|text| !text.is_empty()) {
        sections.push(escape(text));
    }
    if let Some(publisher) = publisher.map(str::trim).filter(|text| !text.is_empty()) {
        sections.push(format!("**Publisher:** {}", escape(publisher)));
    }
    (!sections.is_empty()).then(|| sections.join("\n\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn description_sections_are_separated_by_a_blank_line() {
        assert_eq!(
            description(Some("  A story.  "), Some("DC Comics")).as_deref(),
            Some("A story.\n\n**Publisher:** DC Comics")
        );
        assert_eq!(description(None, None), None);
        assert_eq!(description(Some("   "), None), None);
    }

    #[test]
    fn markdown_syntax_is_escaped() {
        assert_eq!(escape("a * b"), "a \\* b");
        assert_eq!(escape("[link](x)"), "\\[link\\](x)");
        assert_eq!(escape("# heading"), "\\# heading");
        assert_eq!(escape("- item"), "\\- item");
        assert_eq!(escape("plain text"), "plain text");
        assert_eq!(escape("a `code` b"), "a \\`code` b");
        assert_eq!(escape("   indented"), "indented");
    }
}
