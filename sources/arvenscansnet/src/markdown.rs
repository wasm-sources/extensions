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
        |pattern| pattern.replace_all(input, "").into_owned(),
    );
    let text = MARKDOWN_INLINE.as_ref().map_or_else(
        || text.clone(),
        |pattern| pattern.replace_all(&text, r"\$0").into_owned(),
    );
    let text = MARKDOWN_BLOCK_START.as_ref().map_or_else(
        || text.clone(),
        |pattern| pattern.replace_all(&text, r"\$0").into_owned(),
    );
    let text = MARKDOWN_ORDERED_LIST.as_ref().map_or_else(
        || text.clone(),
        |pattern| pattern.replace_all(&text, r"$1\$2$3").into_owned(),
    );
    escape_backticks(&text)
}

fn escape_backticks(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for (index, ch) in input.char_indices() {
        if ch == '`' && input[index + 1..].contains('`') {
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

    pub(crate) fn description(&mut self, text: Option<&str>) {
        self.add(text.map(|value| escape_markdown(value.trim())));
    }

    pub(crate) fn alt_titles(&mut self, titles: &[String], label: &str) {
        let mut seen: Vec<&str> = Vec::new();
        let mut lines: Vec<String> = Vec::new();
        for title in titles {
            let title = title.trim();
            if title.is_empty() || seen.contains(&title) {
                continue;
            }
            seen.push(title);
            lines.push(escape_markdown(title));
        }
        if lines.is_empty() {
            return;
        }
        let mut list = format!("**{}:**", escape_markdown(label));
        for line in lines {
            list.push_str("\n- ");
            list.push_str(&line);
        }
        self.add(Some(list));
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
    fn escapes_markdown_syntax() {
        assert_eq!(
            escape_markdown("F*cking Reincarnation"),
            r"F\*cking Reincarnation"
        );
        assert_eq!(escape_markdown("  indented"), "indented");
        assert_eq!(escape_markdown("# heading"), r"\# heading");
        assert_eq!(escape_markdown("1. item"), r"1\. item");
        assert_eq!(escape_markdown("a `pair` of ticks"), "a \\`pair` of ticks");
    }

    #[test]
    fn joins_description_and_alt_titles() {
        let mut builder = MarkdownDescription::default();
        builder.description(Some(" plain "));
        builder.alt_titles(
            &["One".to_owned(), "Two".to_owned(), "One".to_owned()],
            "Also known as",
        );
        assert_eq!(
            builder.build().as_deref(),
            Some("plain\n\n**Also known as:**\n- One\n- Two")
        );
    }
}
