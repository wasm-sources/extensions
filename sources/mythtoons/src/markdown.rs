use std::sync::LazyLock;

use regex::Regex;

static MARKDOWN_INDENT: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"(?m)^[ \t]+").ok());
static MARKDOWN_INLINE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"[\\*_\[\]<]").ok());
static MARKDOWN_BLOCK_START: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(r"(?m)^(?:>|#{1,6}(?:[ \t\r\n]|$)|[-+](?:[ \t\r\n]|$)|~{3}|[-=:|~][-=:|~ \t]*$)")
        .ok()
});
static MARKDOWN_ORDERED_LIST: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?m)^(\d{1,9})([.)])([ \t\r\n]|$)").ok());

fn escape_markdown(input: &str) -> String {
    let s = MARKDOWN_INDENT.as_ref().map_or_else(
        || input.to_owned(),
        |re| re.replace_all(input, "").into_owned(),
    );
    let s = MARKDOWN_INLINE
        .as_ref()
        .map_or_else(|| s.clone(), |re| re.replace_all(&s, r"\$0").into_owned());
    let s = MARKDOWN_BLOCK_START
        .as_ref()
        .map_or_else(|| s.clone(), |re| re.replace_all(&s, r"\$0").into_owned());
    let s = MARKDOWN_ORDERED_LIST.as_ref().map_or_else(
        || s.clone(),
        |re| re.replace_all(&s, r"$1\$2$3").into_owned(),
    );
    escape_backticks(&s)
}

fn escape_backticks(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    for (idx, character) in input.char_indices() {
        if character == '`'
            && bytes
                .get(idx + 1..)
                .is_some_and(|rest| rest.contains(&b'`'))
        {
            out.push('\\');
        }
        out.push(character);
    }
    out
}

fn markdown_list(label: &str, items: &[String]) -> Option<String> {
    let lines: Vec<&String> = items
        .iter()
        .filter(|item| !item.trim().is_empty())
        .collect();
    if lines.is_empty() {
        return None;
    }
    let mut out = format!("**{}:**", escape_markdown(label));
    for line in lines {
        out.push_str("\n- ");
        out.push_str(line);
    }
    Some(out)
}

pub(crate) fn description(text: Option<&str>, alternative_titles: &[&str]) -> Option<String> {
    let mut sections: Vec<String> = Vec::new();
    if let Some(text) = text.map(str::trim).filter(|text| !text.is_empty()) {
        sections.push(escape_markdown(text));
    }
    let mut seen: Vec<String> = Vec::new();
    let titles: Vec<String> = alternative_titles
        .iter()
        .map(|title| title.trim())
        .filter(|title| !title.is_empty())
        .filter(|title| {
            let folded = title.to_lowercase();
            if seen.contains(&folded) {
                false
            } else {
                seen.push(folded);
                true
            }
        })
        .map(escape_markdown)
        .collect();
    if let Some(list) = markdown_list("Alternative Names", &titles) {
        sections.push(list);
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
    fn plain_descriptions_are_trimmed_and_kept() {
        assert_eq!(
            description(Some("  A story.\r\nNext line.  "), &[]).as_deref(),
            Some("A story.\r\nNext line.")
        );
        assert_eq!(description(None, &[]), None);
        assert_eq!(description(Some("   "), &[]), None);
    }

    #[test]
    fn alternative_titles_become_a_list() {
        assert_eq!(
            description(Some("Text"), &["Other Name"]).as_deref(),
            Some("Text\n\n**Alternative Names:**\n- Other Name")
        );
    }

    #[test]
    fn markdown_characters_are_escaped() {
        assert_eq!(
            description(Some("a*b _c_ [d] <e>"), &[]).as_deref(),
            Some(r"a\*b \_c\_ \[d\] \<e>")
        );
    }
}
