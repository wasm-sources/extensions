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

pub(crate) fn escape_markdown(input: &str) -> String {
    let text = MARKDOWN_INDENT.as_ref().map_or_else(
        || input.to_owned(),
        |regex| regex.replace_all(input, "").into_owned(),
    );
    let text = MARKDOWN_INLINE.as_ref().map_or_else(
        || text.clone(),
        |regex| regex.replace_all(&text, r"\$0").into_owned(),
    );
    let text = MARKDOWN_BLOCK_START.as_ref().map_or_else(
        || text.clone(),
        |regex| regex.replace_all(&text, r"\$0").into_owned(),
    );
    let text = MARKDOWN_ORDERED_LIST.as_ref().map_or_else(
        || text.clone(),
        |regex| regex.replace_all(&text, r"$1\$2$3").into_owned(),
    );
    escape_backticks(&text)
}

fn escape_backticks(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    for (index, character) in input.char_indices() {
        if character == '`'
            && bytes
                .get(index + 1..)
                .is_some_and(|rest| rest.contains(&b'`'))
        {
            out.push('\\');
        }
        out.push(character);
    }
    out
}

#[must_use]
pub(crate) fn markdown_list(label: &str, items: &[String]) -> Option<String> {
    let mut seen: Vec<&str> = Vec::new();
    for item in items.iter().map(|item| item.trim()) {
        if !item.is_empty() && !seen.contains(&item) {
            seen.push(item);
        }
    }
    if seen.is_empty() {
        return None;
    }
    let mut out = format!("**{}:**", escape_markdown(label));
    for line in seen {
        out.push_str("\n- ");
        out.push_str(&escape_markdown(line));
    }
    Some(out)
}

#[must_use]
pub(crate) fn description(description: Option<&str>, alt_titles: &[String]) -> Option<String> {
    let mut sections = Vec::new();
    if let Some(text) = description.map(str::trim).filter(|text| !text.is_empty()) {
        sections.push(escape_markdown(text));
    }
    if let Some(list) = markdown_list("Alternative Names", alt_titles) {
        sections.push(list);
    }
    (!sections.is_empty()).then(|| sections.join("\n\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes_markdown_syntax() {
        assert_eq!(escape_markdown("a *b* [c]"), r"a \*b\* \[c\]");
        assert_eq!(escape_markdown("# Title"), r"\# Title");
        assert_eq!(escape_markdown("1. one"), r"1\. one");
    }

    #[test]
    fn builds_description_and_alt_titles() {
        assert_eq!(
            description(Some(" Plain "), &["Alt".to_owned()]).as_deref(),
            Some("Plain\n\n**Alternative Names:**\n- Alt")
        );
        assert_eq!(description(None, &[]), None);
    }
}
