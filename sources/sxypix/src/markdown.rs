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

fn encode_markdown_url(url: &str) -> String {
    url.replace(' ', "%20")
        .replace('(', "%28")
        .replace(')', "%29")
        .replace('`', "%60")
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

    pub(crate) fn info(&mut self, facts: &[Option<String>]) {
        let parts: Vec<String> = facts
            .iter()
            .flatten()
            .filter(|fact| !fact.trim().is_empty())
            .map(|fact| escape_markdown(fact.trim()))
            .collect();
        self.add_inline(Some(parts.join(" · ")));
    }

    pub(crate) fn links(&mut self, links: &[(String, String)], label: &str) {
        let items: Vec<String> = links
            .iter()
            .filter(|(_, url)| !url.trim().is_empty())
            .map(|(text, url)| format!("[{}]({})", escape_markdown(text), encode_markdown_url(url)))
            .collect();
        self.add(markdown_list(label, &items));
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
    fn info_and_link_lists_are_separated_by_blank_lines() {
        let mut builder = MarkdownDescription::default();
        builder.info(&[
            Some("27 pix".to_owned()),
            Some("1.6k views".to_owned()),
            None,
        ]);
        builder.links(
            &[(
                "Kali Roses".to_owned(),
                "https://www.sxypix.com/s/Kali-Roses/trend".to_owned(),
            )],
            "Models",
        );
        assert_eq!(
            builder.build().as_deref(),
            Some(
                "27 pix · 1.6k views\n\n**Models:**\n- [Kali Roses](https://www.sxypix.com/s/Kali-Roses/trend)"
            )
        );
    }

    #[test]
    fn blank_facts_and_links_add_nothing() {
        let mut builder = MarkdownDescription::default();
        builder.info(&[None, Some("  ".to_owned())]);
        builder.links(&[], "Tags");
        assert_eq!(builder.build(), None);
    }

    #[test]
    fn markdown_syntax_in_site_text_is_escaped() {
        let mut builder = MarkdownDescription::default();
        builder.info(&[Some("#1 <tag>".to_owned())]);
        assert_eq!(builder.build().as_deref(), Some(r"#1 \<tag>"));
    }
}
