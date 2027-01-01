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

pub(crate) fn alt_title_list(titles: &[String]) -> Option<String> {
    let mut seen: Vec<String> = Vec::new();
    let mut items = Vec::new();
    for title in titles {
        let title = title.trim();
        if title.is_empty() || seen.iter().any(|seen| seen == title) {
            continue;
        }
        seen.push(title.to_owned());
        items.push(format!("- {}", escape_markdown(title)));
    }
    if items.is_empty() {
        return None;
    }
    Some(format!("**Alternative Names:**\n{}", items.join("\n")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes_markdown_syntax() {
        assert_eq!(escape_markdown("2 * 3 = 6 [x]"), r"2 \* 3 = 6 \[x\]");
        assert_eq!(escape_markdown("plain text"), "plain text");
    }

    #[test]
    fn lists_alternative_names_once() {
        let titles = vec!["First".to_owned(), " First ".to_owned()];
        assert_eq!(
            alt_title_list(&titles).as_deref(),
            Some("**Alternative Names:**\n- First")
        );
        assert_eq!(alt_title_list(&[]), None);
    }
}
