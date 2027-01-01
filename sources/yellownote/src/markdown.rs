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
    let indented_away = MARKDOWN_INDENT.as_ref().map_or_else(
        || input.to_owned(),
        |re| re.replace_all(input, "").into_owned(),
    );
    let inlined = MARKDOWN_INLINE.as_ref().map_or_else(
        || indented_away.clone(),
        |re| re.replace_all(&indented_away, r"\$0").into_owned(),
    );
    let blocked = MARKDOWN_BLOCK_START.as_ref().map_or_else(
        || inlined.clone(),
        |re| re.replace_all(&inlined, r"\$0").into_owned(),
    );
    let listed = MARKDOWN_ORDERED_LIST.as_ref().map_or_else(
        || blocked.clone(),
        |re| re.replace_all(&blocked, r"$1\$2$3").into_owned(),
    );
    escape_backticks(&listed)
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
        let parts: Vec<String> = facts
            .iter()
            .flatten()
            .filter(|fact| !fact.trim().is_empty())
            .map(|fact| escape_markdown(fact.trim()))
            .collect();
        self.add_inline(Some(parts.join(" · ")));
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
    fn the_media_count_is_the_only_fact() {
        let mut builder = MarkdownDescription::default();
        builder.info(&[None, Some("18P + 6V".to_owned())]);
        assert_eq!(builder.build().as_deref(), Some("18P + 6V"));
    }

    #[test]
    fn nothing_to_add_builds_nothing() {
        let mut builder = MarkdownDescription::default();
        builder.info(&[None, Some(String::new())]);
        assert_eq!(builder.build(), None);
    }
}
