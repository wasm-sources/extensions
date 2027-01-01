use std::sync::LazyLock;

use regex::Regex;

static MARKDOWN_INDENT: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"(?m)^[ \t]+").ok());
static MARKDOWN_INLINE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"[\\*_\[\]<]").ok());
static MARKDOWN_BLOCK: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(r"(?m)^(?:>|#{1,6}(?:[ \t\r\n]|$)|[-+](?:[ \t\r\n]|$)|~{3}|[-=:|~][-=:|~ \t]*$)")
        .ok()
});
static MARKDOWN_ORDERED: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?m)^(\d{1,9})([.)])([ \t\r\n]|$)").ok());
static PARAGRAPH_BREAK: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\n+").ok());

pub(crate) fn paragraphs(input: &str) -> String {
    PARAGRAPH_BREAK.as_ref().map_or_else(
        || input.to_owned(),
        |regex| regex.replace_all(input, "\n\n").into_owned(),
    )
}

pub(crate) fn escape_markdown(input: &str) -> String {
    let mut text = MARKDOWN_INDENT.as_ref().map_or_else(
        || input.to_owned(),
        |regex| regex.replace_all(input, "").into_owned(),
    );
    text = MARKDOWN_INLINE.as_ref().map_or_else(
        || text.clone(),
        |regex| regex.replace_all(&text, r"\$0").into_owned(),
    );
    text = MARKDOWN_BLOCK.as_ref().map_or_else(
        || text.clone(),
        |regex| regex.replace_all(&text, r"\$0").into_owned(),
    );
    text = MARKDOWN_ORDERED.as_ref().map_or_else(
        || text.clone(),
        |regex| regex.replace_all(&text, r"$1\$2$3").into_owned(),
    );
    escape_backticks(&text)
}

fn escape_backticks(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    for (index, ch) in input.char_indices() {
        if ch == '`'
            && bytes
                .get(index + 1..)
                .is_some_and(|rest| rest.contains(&b'`'))
        {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paragraph_runs_collapse_to_blank_lines() {
        assert_eq!(paragraphs("a\nb\n\n\nc"), "a\n\nb\n\nc");
    }

    #[test]
    fn inline_markdown_is_escaped() {
        assert_eq!(escape_markdown("a *b* [c] <d>"), r"a \*b\* \[c\] \<d>");
    }
}
