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
        self.add(text.map(|text| escape_markdown(text.trim())));
    }

    pub(crate) fn field(&mut self, label: &str, value: Option<&str>) {
        let formatted = value
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(|value| format!("**{}:** {}", escape_markdown(label), escape_markdown(value)));
        self.add_inline(formatted);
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
    fn a_description_is_followed_by_the_language_field() {
        let mut builder = MarkdownDescription::default();
        builder.description(Some("Apollo, the God of the Sun."));
        builder.field("Language", Some("English"));
        assert_eq!(
            builder.build().as_deref(),
            Some("Apollo, the God of the Sun.\n\n**Language:** English")
        );
    }

    #[test]
    fn markdown_syntax_in_the_description_is_escaped() {
        let mut builder = MarkdownDescription::default();
        builder.description(Some("**bold** # heading"));
        assert_eq!(builder.build().as_deref(), Some(r"\*\*bold\*\* # heading"));
    }

    #[test]
    fn a_heading_at_the_start_of_a_line_is_escaped() {
        let mut builder = MarkdownDescription::default();
        builder.description(Some("# heading\ntext"));
        let built = builder.build();
        assert_eq!(built.as_deref(), Some("\\# heading\ntext"));
    }

    #[test]
    fn a_missing_description_leaves_only_the_field() {
        let mut builder = MarkdownDescription::default();
        builder.description(None);
        builder.field("Language", Some("English"));
        assert_eq!(builder.build().as_deref(), Some("**Language:** English"));
    }
}
