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

#[must_use]
pub(crate) fn escape_markdown(input: &str) -> String {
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
    for (idx, ch) in input.char_indices() {
        if ch == '`'
            && bytes
                .get(idx + 1..)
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
    fn plain_text_is_only_trimmed_by_the_caller() {
        assert_eq!(escape_markdown("Hello world"), "Hello world");
    }

    #[test]
    fn inline_markers_are_escaped() {
        assert_eq!(
            escape_markdown("a *b* _c_ [d] <e>"),
            r"a \*b\* \_c\_ \[d\] \<e>"
        );
    }

    #[test]
    fn block_markers_are_escaped() {
        assert_eq!(escape_markdown("# heading"), r"\# heading");
        assert_eq!(escape_markdown("- item"), r"\- item");
        assert_eq!(escape_markdown("1. item"), r"1\. item");
        assert_eq!(escape_markdown("2) item"), r"2\) item");
        assert_eq!(escape_markdown("---"), r"\---");
    }

    #[test]
    fn indentation_is_removed() {
        assert_eq!(escape_markdown("  a\n\tb"), "a\nb");
    }

    #[test]
    fn only_pairing_backticks_are_escaped() {
        assert_eq!(escape_markdown("`a` and `b"), r"\`a\` and `b");
    }
}
