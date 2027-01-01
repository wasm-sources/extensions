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
    LazyLock::new(|| Regex::new(r"(?m)^([0-9]{1,9})([.)])([ \t\r\n]|$)").ok());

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

fn markdown_list(label: &str, items: &[String]) -> Option<String> {
    if items.iter().all(|item| item.trim().is_empty()) {
        return None;
    }
    let mut out = format!("**{}:**", escape_markdown(label));
    for item in items {
        out.push_str("\n- ");
        out.push_str(item);
    }
    Some(out)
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
        self.add(markdown_list("Alternative Names", &items));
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

    fn builder_with_field(label: &str, value: &str) -> Option<String> {
        let mut builder = MarkdownDescription::default();
        builder.field(label, Some(value));
        builder.build()
    }

    #[test]
    fn fields_are_bold_labels() {
        assert_eq!(
            builder_with_field("Tipo", "Novela Web").as_deref(),
            Some("**Tipo:** Novela Web")
        );
        assert_eq!(builder_with_field("Tipo", "  "), None);
    }

    #[test]
    fn alt_titles_are_a_deduplicated_list() {
        let mut builder = MarkdownDescription::default();
        builder.alt_titles(&["Uno".to_owned(), " Dos ".to_owned(), "Uno".to_owned()]);
        assert_eq!(
            builder.build().as_deref(),
            Some("**Alternative Names:**\n- Uno\n- Dos")
        );
    }

    #[test]
    fn descriptions_escape_markdown_syntax() {
        let mut builder = MarkdownDescription::default();
        builder.description(Some("a *b* [c]"));
        assert_eq!(builder.build().as_deref(), Some("a \\*b\\* \\[c\\]"));
    }
}
