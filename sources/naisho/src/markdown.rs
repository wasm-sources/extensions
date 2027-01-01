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

fn markdown_list(label: &str, items: &[String]) -> Option<String> {
    let lines: Vec<&String> = items
        .iter()
        .filter(|line| !line.trim().is_empty())
        .collect();
    if lines.is_empty() {
        return None;
    }
    let mut out = format!("**{}:**", escape_markdown(label));
    for line in lines {
        out.push_str("\n- ");
        out.push_str(line);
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

    pub(crate) fn field(&mut self, label: &str, value: Option<&str>) {
        let formatted = value
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(|value| format!("**{}:** {}", escape_markdown(label), escape_markdown(value)));
        self.add_inline(formatted);
    }

    pub(crate) fn field_values(&mut self, label: &str, values: &[String]) {
        let joined = values
            .iter()
            .filter(|value| !value.trim().is_empty())
            .map(|value| value.trim())
            .collect::<Vec<_>>()
            .join(", ");
        self.field(label, Some(&joined));
    }

    pub(crate) fn alt_titles(&mut self, titles: &[String]) {
        let mut seen = HashSet::new();
        let items: Vec<String> = titles
            .iter()
            .map(|title| title.trim().to_owned())
            .filter(|title| !title.is_empty())
            .filter(|title| seen.insert(title.clone()))
            .map(|title| escape_markdown(&title))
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

    #[test]
    fn fields_share_one_line() {
        let mut builder = MarkdownDescription::default();
        builder.field_values("Category", &["Artist CG".to_owned()]);
        builder.field_values("Language", &["japanese".to_owned()]);
        builder.field("Pages", Some("6"));
        assert_eq!(
            builder.build().as_deref(),
            Some("**Category:** Artist CG · **Language:** japanese · **Pages:** 6")
        );
    }

    #[test]
    fn an_empty_field_is_skipped() {
        let mut builder = MarkdownDescription::default();
        builder.field_values("Category", &[]);
        builder.field("Pages", Some("  "));
        assert_eq!(builder.build(), None);
    }

    #[test]
    fn alternative_names_are_a_list_without_repeats() {
        let mut builder = MarkdownDescription::default();
        builder.field_values("Category", &["Manga".to_owned()]);
        builder.alt_titles(&["A".to_owned(), "A".to_owned(), " B ".to_owned()]);
        assert_eq!(
            builder.build().as_deref(),
            Some("**Category:** Manga\n\n**Alternative Names:**\n- A\n- B")
        );
    }
}
