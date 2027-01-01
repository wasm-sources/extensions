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

#[derive(Default)]
pub(crate) struct MarkdownDescription {
    sections: Vec<String>,
    last_is_inline: bool,
}

impl MarkdownDescription {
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

    pub(crate) fn info(&mut self, facts: &[Option<String>]) {
        let kept: Vec<String> = facts
            .iter()
            .flatten()
            .filter(|fact| !fact.trim().is_empty())
            .map(|fact| escape_markdown(fact.trim()))
            .collect();
        if !kept.is_empty() {
            self.add_inline(Some(kept.join(" · ")));
        }
    }

    pub(crate) fn field(&mut self, label: &str, values: &[String]) {
        let joined: Vec<String> = values
            .iter()
            .filter(|value| !value.trim().is_empty())
            .map(|value| value.trim().to_owned())
            .collect();
        let value = (!joined.is_empty()).then(|| joined.join(", "));
        self.add_inline(value.map(|value| {
            format!(
                "**{}:** {}",
                escape_markdown(label),
                escape_markdown(&value)
            )
        }));
    }

    #[must_use]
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
    fn info_and_field_share_a_line() {
        let mut builder = MarkdownDescription::default();
        builder.info(&[Some("32 pages".to_owned())]);
        builder.field("Categories", &["strawberry shortcake".to_owned()]);
        assert_eq!(
            builder.build().as_deref(),
            Some("32 pages · **Categories:** strawberry shortcake")
        );
    }

    #[test]
    fn empty_input_adds_nothing() {
        let mut builder = MarkdownDescription::default();
        builder.info(&[None, Some("  ".to_owned())]);
        builder.field("Categories", &[]);
        assert!(builder.build().is_none());
    }

    #[test]
    fn values_are_escaped() {
        let mut builder = MarkdownDescription::default();
        builder.field("Tags", &["a *b*".to_owned()]);
        assert_eq!(builder.build().as_deref(), Some(r"**Tags:** a \*b\*"));
    }
}
