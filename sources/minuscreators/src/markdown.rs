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

pub(crate) fn escape_markdown(input: &str) -> String {
    let value = MARKDOWN_INDENT.as_ref().map_or_else(
        || input.to_owned(),
        |re| re.replace_all(input, "").into_owned(),
    );
    let value = MARKDOWN_INLINE.as_ref().map_or_else(
        || value.clone(),
        |re| re.replace_all(&value, r"\$0").into_owned(),
    );
    let value = MARKDOWN_BLOCK_START.as_ref().map_or_else(
        || value.clone(),
        |re| re.replace_all(&value, r"\$0").into_owned(),
    );
    let value = MARKDOWN_ORDERED_LIST.as_ref().map_or_else(
        || value.clone(),
        |re| re.replace_all(&value, r"$1\$2$3").into_owned(),
    );
    escape_backticks(&value)
}

#[derive(Default)]
pub(crate) struct MarkdownDescription {
    sections: Vec<String>,
}

impl MarkdownDescription {
    pub(crate) fn description(&mut self, text: Option<&str>) {
        let Some(value) = text.map(|value| escape_markdown(value.trim())) else {
            return;
        };
        if value.trim().is_empty() {
            return;
        }
        self.sections.push(value);
    }

    pub(crate) fn build(self) -> Option<String> {
        if self.sections.is_empty() {
            None
        } else {
            Some(self.sections.join("\n\n"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes_markdown_syntax_in_plain_text() {
        assert_eq!(escape_markdown("a *b* [c] <d>"), r"a \*b\* \[c\] \<d>");
        assert_eq!(escape_markdown("# heading"), r"\# heading");
        assert_eq!(escape_markdown("plain text"), "plain text");
    }

    #[test]
    fn blank_descriptions_add_no_section() {
        let mut builder = MarkdownDescription::default();
        builder.description(Some("   "));
        assert_eq!(builder.build(), None);

        let mut builder = MarkdownDescription::default();
        builder.description(Some(" Body "));
        assert_eq!(builder.build().as_deref(), Some("Body"));
    }
}
