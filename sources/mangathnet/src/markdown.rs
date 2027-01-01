use std::collections::HashSet;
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
    last_is_inline: bool,
}

impl MarkdownDescription {
    fn add(&mut self, section: Option<String>) {
        let Some(section) = section else {
            return;
        };
        if section.trim().is_empty() {
            return;
        }
        self.sections.push(section);
        self.last_is_inline = false;
    }

    fn add_inline(&mut self, text: Option<String>) {
        let Some(text) = text else {
            return;
        };
        if text.trim().is_empty() {
            return;
        }
        if self.last_is_inline {
            if let Some(last) = self.sections.last_mut() {
                last.push_str(" · ");
                last.push_str(&text);
            }
        } else {
            self.sections.push(text);
        }
        self.last_is_inline = true;
    }

    pub(crate) fn description(&mut self, text: Option<&str>) {
        self.add(text.map(|value| escape_markdown(value.trim())));
    }

    pub(crate) fn field(&mut self, label: &str, value: Option<&str>) {
        let formatted = value
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(|value| format!("**{}:** {}", escape_markdown(label), escape_markdown(value)));
        self.add_inline(formatted);
    }

    pub(crate) fn alt_titles(&mut self, titles: &[String]) {
        let mut seen = HashSet::new();
        let items: Vec<String> = titles
            .iter()
            .map(|title| title.trim())
            .filter(|title| !title.is_empty())
            .filter(|title| seen.insert((*title).to_owned()))
            .map(escape_markdown)
            .collect();
        if items.is_empty() {
            return;
        }
        let mut section = "**Alternative Names:**".to_owned();
        for item in items {
            section.push_str("\n- ");
            section.push_str(&item);
        }
        self.add(Some(section));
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
        assert_eq!(escape_markdown("1. step"), r"1\. step");
        assert_eq!(escape_markdown("plain text"), "plain text");
    }

    #[test]
    fn builds_sections_in_order() {
        let mut builder = MarkdownDescription::default();
        builder.description(Some(" Synopsis "));
        builder.field("Translator", Some(" me "));
        builder.alt_titles(&["A".to_owned(), "A".to_owned(), " ".to_owned()]);
        assert_eq!(
            builder.build().as_deref(),
            Some("Synopsis\n\n**Translator:** me\n\n**Alternative Names:**\n- A")
        );
    }
}
