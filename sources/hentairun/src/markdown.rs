use std::sync::LazyLock;

use regex::Regex;

static MARKDOWN_INDENT: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"(?m)^[ \t]+").ok());
static MARKDOWN_INLINE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"[\*_\[\]<]").ok());
static MARKDOWN_BLOCK_START: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(r"(?m)^(?:>|#{1,6}(?:[ \t\r\n]|$)|[-+](?:[ \t\r\n]|$)|~{3}|[-=:|~][-=:|~ \t]*$)")
        .ok()
});
static MARKDOWN_ORDERED_LIST: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?m)^([0-9]{1,9})([.)])([ \t\r\n]|$)").ok());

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
pub(crate) struct Description {
    sections: Vec<String>,
    last_is_inline: bool,
}

impl Description {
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

    pub(crate) fn field(&mut self, label: &str, values: &[String]) {
        let joined = values
            .iter()
            .filter(|value| !value.trim().is_empty())
            .map(|value| escape_markdown(value.trim()))
            .collect::<Vec<_>>()
            .join(", ");
        if joined.is_empty() {
            return;
        }
        self.add_inline(Some(format!("**{}:** {joined}", escape_markdown(label))));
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
    fn joins_fields_on_one_line_and_escapes_text() {
        let mut builder = Description::default();
        builder.field("Parodies", &["a".to_owned(), "b".to_owned()]);
        builder.field("Category", &["western".to_owned()]);
        builder.field("Groups", &[String::new()]);
        assert_eq!(
            builder.build().as_deref(),
            Some("**Parodies:** a, b · **Category:** western")
        );
        assert_eq!(escape_markdown("[x]"), r"\[x\]");
    }
}
