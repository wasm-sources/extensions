use std::sync::LazyLock;

use regex::Regex;

static INDENT: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"(?m)^[ \t]+").ok());
static INLINE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"[\\*_\[\]<]").ok());

fn escape_markdown(text: &str) -> String {
    let text = strip_indent(INDENT.as_ref(), text);
    let text = escape_matches(INLINE.as_ref(), &text);
    let text = escape_block_starts(&text);
    escape_backticks(&text)
}

fn escape_block_starts(text: &str) -> String {
    text.split('\n')
        .map(escape_line)
        .collect::<Vec<_>>()
        .join("\n")
}

fn escape_line(line: &str) -> String {
    if line.starts_with('>')
        || line.starts_with("~~~")
        || is_heading(line)
        || starts_with_list_marker(line)
        || is_setext_line(line)
    {
        return format!("\\{line}");
    }
    if let Some(position) = ordered_marker(line) {
        let mut escaped = line.to_owned();
        escaped.insert(position, '\\');
        return escaped;
    }
    line.to_owned()
}

fn is_heading(line: &str) -> bool {
    let hashes = line
        .chars()
        .take_while(|character| *character == '#')
        .count();
    (1..=6).contains(&hashes) && line.chars().nth(hashes).is_none_or(char::is_whitespace)
}

fn starts_with_list_marker(line: &str) -> bool {
    let mut characters = line.chars();
    match characters.next() {
        Some('-' | '+') => characters.next().is_none_or(char::is_whitespace),
        _ => false,
    }
}

fn is_setext_line(line: &str) -> bool {
    let mut characters = line.chars();
    matches!(characters.next(), Some('-' | '=' | ':' | '|' | '~'))
        && line
            .chars()
            .all(|character| matches!(character, '-' | '=' | ':' | '|' | '~' | ' ' | '\t'))
}

fn ordered_marker(line: &str) -> Option<usize> {
    let digits = line.chars().take_while(char::is_ascii_digit).count();
    if digits == 0 || digits > 9 {
        return None;
    }
    let marker = line.chars().nth(digits)?;
    if !matches!(marker, '.' | ')') {
        return None;
    }
    let after = line.chars().nth(digits + 1);
    if after.is_some_and(|character| !character.is_whitespace()) {
        return None;
    }
    Some(digits)
}

fn strip_indent(regex: Option<&Regex>, text: &str) -> String {
    regex.map_or_else(
        || text.to_owned(),
        |regex| regex.replace_all(text, "").into_owned(),
    )
}

fn escape_matches(regex: Option<&Regex>, text: &str) -> String {
    regex.map_or_else(
        || text.to_owned(),
        |regex| {
            regex
                .replace_all(text, |captures: &regex::Captures<'_>| {
                    format!("\\{}", &captures[0])
                })
                .into_owned()
        },
    )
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

pub(crate) fn build(
    description: Option<&str>,
    title: Option<&str>,
    alternative_titles: &[String],
) -> Option<String> {
    let mut sections = Vec::new();
    if let Some(description) = description {
        let trimmed = description.trim();
        if !trimmed.is_empty() {
            sections.push(escape_markdown(trimmed));
        }
    }
    let mut names: Vec<String> = Vec::new();
    for name in alternative_titles {
        if Some(name.as_str()) == title {
            continue;
        }
        let trimmed = name.trim();
        if trimmed.is_empty() || names.iter().any(|seen| seen == trimmed) {
            continue;
        }
        names.push(trimmed.to_owned());
    }
    if !names.is_empty() {
        let items: Vec<String> = names.iter().map(|name| escape_markdown(name)).collect();
        sections.push(format!(
            "**Alternative Names:**\n{}",
            items
                .iter()
                .map(|item| format!("- {item}"))
                .collect::<Vec<_>>()
                .join("\n")
        ));
    }
    let joined = sections.join("\n\n");
    (!joined.is_empty()).then_some(joined)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes_markdown_syntax() {
        assert_eq!(escape_markdown("# heading"), "\\# heading");
        assert_eq!(escape_markdown("- item"), "\\- item");
        assert_eq!(escape_markdown("a*b_c<d>"), "a\\*b\\_c\\<d>");
        assert_eq!(escape_markdown("1. ordered"), "1\\. ordered");
        assert_eq!(escape_markdown("  indented"), "indented");
        assert_eq!(escape_markdown("fence ```"), "fence \\`\\``");
    }

    #[test]
    fn joins_description_and_alternative_names() {
        let built = build(
            Some("Plain text."),
            Some("Title"),
            &["Other".to_owned(), "Title".to_owned(), "Other".to_owned()],
        );
        assert_eq!(
            built.as_deref(),
            Some("Plain text.\n\n**Alternative Names:**\n- Other")
        );
        assert_eq!(build(None, None, &[]), None);
        assert_eq!(build(Some("  "), None, &[]), None);
    }
}
