fn escape_markdown(text: &str) -> String {
    let stripped = text
        .split('\n')
        .map(|line| line.trim_start_matches([' ', '\t']))
        .collect::<Vec<_>>()
        .join("\n");
    let inlined = escape_inline(&stripped);
    let blocked = inlined
        .split('\n')
        .map(escape_block)
        .collect::<Vec<_>>()
        .join("\n");
    escape_backticks(&blocked)
}

fn escape_inline(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for character in text.chars() {
        if matches!(character, '\\' | '*' | '_' | '[' | ']' | '<') {
            out.push('\\');
        }
        out.push(character);
    }
    out
}

fn escape_backticks(text: &str) -> String {
    let last = text.rmatch_indices('`').next().map(|(index, _)| index);
    let mut out = String::with_capacity(text.len());
    for (index, character) in text.char_indices() {
        if character == '`' && Some(index) != last {
            out.push('\\');
        }
        out.push(character);
    }
    out
}

fn escape_block(line: &str) -> String {
    let characters: Vec<char> = line.chars().collect();
    if characters.first() == Some(&'>') {
        return format!("\\{line}");
    }
    let hashes = characters
        .iter()
        .take_while(|character| **character == '#')
        .count();
    if (1..=6).contains(&hashes) && is_blank_or_space(characters.get(hashes)) {
        return format!("\\{line}");
    }
    if matches!(characters.first(), Some('-' | '+')) && is_blank_or_space(characters.get(1)) {
        return format!("\\{line}");
    }
    if line.starts_with("~~~") {
        return format!("\\{line}");
    }
    if !characters.is_empty()
        && characters
            .iter()
            .all(|character| matches!(character, '-' | '=' | ':' | '|' | '~' | ' ' | '\t'))
    {
        return format!("\\{line}");
    }
    let digits = characters
        .iter()
        .take_while(|character| character.is_ascii_digit())
        .count();
    if (1..=9).contains(&digits)
        && matches!(characters.get(digits), Some('.' | ')'))
        && is_blank_or_space(characters.get(digits + 1))
    {
        let byte = line
            .char_indices()
            .nth(digits)
            .map_or(line.len(), |(index, _)| index);
        return format!("{}\\{}", &line[..byte], &line[byte..]);
    }
    line.to_owned()
}

fn is_blank_or_space(character: Option<&char>) -> bool {
    character.is_none_or(|character| character.is_whitespace())
}

fn escape_markdown_url(url: &str) -> String {
    url.replace(' ', "%20")
        .replace('(', "%28")
        .replace(')', "%29")
        .replace('`', "%60")
}

fn markdown_list(label: &str, items: &[String]) -> Option<String> {
    let lines: Vec<String> = items
        .iter()
        .filter(|item| !item.trim().is_empty())
        .map(|item| format!("- {item}"))
        .collect();
    if lines.is_empty() {
        None
    } else {
        Some(format!(
            "**{}:**\n{}",
            escape_markdown(label),
            lines.join("\n")
        ))
    }
}

fn link_item(text: &str, url: &str) -> String {
    format!("[{}]({})", escape_markdown(text), escape_markdown_url(url))
}

pub(crate) fn build_description(
    photos: usize,
    models: &[(String, String)],
    channel: Option<&(String, String)>,
) -> Option<String> {
    let mut sections: Vec<String> = Vec::new();
    let fact = format!("{photos} photos");
    if !fact.trim().is_empty() {
        sections.push(escape_markdown(fact.trim()));
    }
    let model_items: Vec<String> = models
        .iter()
        .filter(|(_, url)| !url.trim().is_empty())
        .map(|(text, url)| link_item(text, url))
        .collect();
    if let Some(section) = markdown_list("Models", &model_items) {
        sections.push(section);
    }
    let channel_items: Vec<String> = channel
        .filter(|(_, url)| !url.trim().is_empty())
        .map_or_default(|(text, url)| vec![link_item(text, url)]);
    if let Some(section) = markdown_list("Channel", &channel_items) {
        sections.push(section);
    }
    if sections.is_empty() {
        None
    } else {
        Some(sections.join("\n\n"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn descriptions_join_photos_models_and_the_channel() {
        let models = vec![(
            "Katya Clover".to_owned(),
            "https://hotnakedwomen.com/models/katya-clover/".to_owned(),
        )];
        let channel = (
            "Private Sex Tapes".to_owned(),
            "https://hotnakedwomen.com/channels/private-sex-tapes/".to_owned(),
        );
        assert_eq!(
            build_description(16, &models, Some(&channel)).as_deref(),
            Some(concat!(
                "16 photos\n\n",
                "**Models:**\n- [Katya Clover](https://hotnakedwomen.com/models/katya-clover/)\n\n",
                "**Channel:**\n- [Private Sex Tapes](https://hotnakedwomen.com/channels/private-sex-tapes/)",
            ))
        );
        assert_eq!(build_description(3, &[], None).as_deref(), Some("3 photos"));
    }

    #[test]
    fn urls_encode_the_characters_markdown_cannot_hold() {
        assert_eq!(
            escape_markdown_url("https://site/a b(1).jpg"),
            "https://site/a%20b%281%29.jpg"
        );
    }

    #[test]
    fn text_is_escaped_like_the_original() {
        assert_eq!(escape_markdown("a*b"), "a\\*b");
        assert_eq!(escape_markdown("# heading"), "\\# heading");
        assert_eq!(escape_markdown("1. item"), "1\\. item");
        assert_eq!(escape_markdown("```"), "\\`\\``");
    }
}
