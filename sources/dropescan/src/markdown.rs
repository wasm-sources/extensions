use std::sync::LazyLock;

use regex::Regex;

static MARKDOWN_INDENT: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"(?m)^[ \t]+").ok());
static MARKDOWN_INLINE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"[\\*_\[\]<]").ok());
static MARKDOWN_BLOCK: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(r"(?m)^(?:>|#{1,6}(?:[ \t\r\n]|$)|[-+](?:[ \t\r\n]|$)|~{3}|[-=:|~][-=:|~ \t]*$)")
        .ok()
});
static MARKDOWN_ORDERED: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?m)^(\d{1,9})([.)])([ \t\r\n]|$)").ok());

pub(crate) fn escape_markdown(input: &str) -> String {
    let mut text = MARKDOWN_INDENT.as_ref().map_or_else(
        || input.to_owned(),
        |regex| regex.replace_all(input, "").into_owned(),
    );
    text = MARKDOWN_INLINE.as_ref().map_or_else(
        || text.clone(),
        |regex| regex.replace_all(&text, r"\$0").into_owned(),
    );
    text = MARKDOWN_BLOCK.as_ref().map_or_else(
        || text.clone(),
        |regex| regex.replace_all(&text, r"\$0").into_owned(),
    );
    text = MARKDOWN_ORDERED.as_ref().map_or_else(
        || text.clone(),
        |regex| regex.replace_all(&text, r"$1\$2$3").into_owned(),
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
pub(crate) struct MarkdownDescription {
    sections: Vec<String>,
}

impl MarkdownDescription {
    fn add(&mut self, section: Option<String>) {
        if let Some(section) = section
            && !section.trim().is_empty()
        {
            self.sections.push(section);
        }
    }

    pub(crate) fn info(&mut self, facts: &[Option<String>]) {
        let joined: Vec<String> = facts
            .iter()
            .flatten()
            .map(|fact| escape_markdown(fact.trim()))
            .filter(|fact| !fact.is_empty())
            .collect();
        if !joined.is_empty() {
            self.add(Some(joined.join(" · ")));
        }
    }

    pub(crate) fn description(&mut self, text: Option<&str>) {
        self.add(text.map(|text| escape_markdown(text.trim())));
    }

    pub(crate) fn alt_titles(&mut self, titles: &[String], label: &str) {
        let mut names: Vec<String> = titles
            .iter()
            .map(|title| title.trim().to_owned())
            .filter(|title| !title.is_empty())
            .collect();
        let mut seen = Vec::new();
        names.retain(|name| {
            if seen.contains(name) {
                false
            } else {
                seen.push(name.clone());
                true
            }
        });
        if names.is_empty() {
            return;
        }
        let lines = names
            .iter()
            .map(|name| format!("- {}", escape_markdown(name)))
            .collect::<Vec<_>>()
            .join("\n");
        self.add(Some(format!("**{}:**\n{lines}", escape_markdown(label))));
    }

    pub(crate) fn build(self) -> Option<String> {
        let joined = self.sections.join("\n\n");
        (!joined.is_empty()).then_some(joined)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_the_same_section_layout_as_keiyoushi() {
        let mut builder = MarkdownDescription::default();
        builder.info(&[Some("2020".to_owned()), None]);
        builder.description(Some("a *b*"));
        builder.alt_titles(&["c".to_owned(), "c".to_owned()], "Títulos alternativos");
        assert_eq!(
            builder.build().as_deref(),
            Some("2020\n\na \\*b\\*\n\n**Títulos alternativos:**\n- c")
        );
    }
}
