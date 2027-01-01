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
        |re| re.replace_all(input, "").into_owned(),
    );
    let text = MARKDOWN_INLINE.as_ref().map_or_else(
        || text.clone(),
        |re| re.replace_all(&text, r"\$0").into_owned(),
    );
    let text = MARKDOWN_BLOCK_START.as_ref().map_or_else(
        || text.clone(),
        |re| re.replace_all(&text, r"\$0").into_owned(),
    );
    let text = MARKDOWN_ORDERED_LIST.as_ref().map_or_else(
        || text.clone(),
        |re| re.replace_all(&text, r"$1\$2$3").into_owned(),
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

#[derive(Default)]
pub(crate) struct Description {
    sections: Vec<String>,
    last_inline: bool,
}

impl Description {
    fn add_inline(&mut self, text: String) {
        if text.trim().is_empty() {
            return;
        }
        if self.last_inline
            && let Some(section) = self.sections.last_mut()
        {
            section.push_str(" · ");
            section.push_str(&text);
        } else {
            self.sections.push(text);
        }
        self.last_inline = true;
    }

    pub(crate) fn field(&mut self, label: &str, values: &[String]) {
        let joined = values
            .iter()
            .map(|value| value.trim())
            .filter(|value| !value.is_empty())
            .collect::<Vec<_>>()
            .join(", ");
        if joined.is_empty() {
            return;
        }
        self.add_inline(format!(
            "**{}:** {}",
            escape_markdown(label),
            escape_markdown(&joined)
        ));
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

    fn values(items: &[&str]) -> Vec<String> {
        items.iter().map(|item| (*item).to_owned()).collect()
    }

    #[test]
    fn fields_share_one_line_and_skip_empty_values() {
        let mut description = Description::default();
        description.field("Parodies", &values(&["original"]));
        description.field("Characters", &values(&[]));
        description.field("Language", &values(&["日本語"]));
        assert_eq!(
            description.build(),
            Some("**Parodies:** original · **Language:** 日本語".to_owned())
        );
    }

    #[test]
    fn values_are_joined_and_blank_entries_dropped() {
        let mut description = Description::default();
        description.field("Artists", &values(&[" a ", "", "b"]));
        assert_eq!(description.build(), Some("**Artists:** a, b".to_owned()));
    }

    #[test]
    fn markdown_syntax_is_escaped() {
        assert_eq!(escape_markdown("*star*"), r"\*star\*");
        assert_eq!(escape_markdown("- item"), r"\- item");
        assert_eq!(escape_markdown("a_b"), r"a\_b");
        assert_eq!(escape_markdown("`code`"), r"\`code`");
    }
}
