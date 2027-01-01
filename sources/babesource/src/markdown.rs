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

fn encode_markdown_url(url: &str) -> String {
    url.replace(' ', "%20")
        .replace('(', "%28")
        .replace(')', "%29")
        .replace('`', "%60")
}

fn markdown_list(label: &str, items: &[String]) -> Option<String> {
    let lines: Vec<&String> = items
        .iter()
        .filter(|item| !item.trim().is_empty())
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
pub(crate) struct Description {
    sections: Vec<String>,
}

impl Description {
    fn add(&mut self, section: Option<String>) {
        let Some(section) = section else {
            return;
        };
        if section.trim().is_empty() {
            return;
        }
        self.sections.push(section);
    }

    pub(crate) fn info(&mut self, facts: &[Option<String>]) {
        let joined = facts
            .iter()
            .flatten()
            .filter(|fact| !fact.trim().is_empty())
            .map(|fact| escape_markdown(fact.trim()))
            .collect::<Vec<_>>()
            .join(" · ");
        self.add(Some(joined));
    }

    pub(crate) fn links(&mut self, label: &str, links: &[(String, Option<String>)]) {
        let items: Vec<String> = links
            .iter()
            .filter_map(|(text, url)| {
                let url = url.as_deref().filter(|url| !url.trim().is_empty())?;
                Some(format!(
                    "[{}]({})",
                    escape_markdown(text),
                    encode_markdown_url(url)
                ))
            })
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
    fn escapes_markdown_syntax() {
        assert_eq!(escape_markdown("*a* [b] <c>"), "\\*a\\* \\[b\\] \\<c>");
        assert_eq!(escape_markdown("  indented"), "indented");
        assert_eq!(escape_markdown("plain text"), "plain text");
    }

    #[test]
    fn info_joins_facts_with_middle_dots() {
        let mut description = Description::default();
        description.info(&[
            Some("75% liked".to_owned()),
            Some("1,447 votes".to_owned()),
            None,
            Some(" ".to_owned()),
            Some("15 photos".to_owned()),
        ]);
        assert_eq!(
            description.build(),
            Some("75% liked · 1,447 votes · 15 photos".to_owned())
        );
    }

    #[test]
    fn links_build_a_list_with_encoded_urls() {
        let mut description = Description::default();
        description.links(
            "Paysite",
            &[(
                "Big (Site)".to_owned(),
                Some("https://babesource.com/paysites/1/a b/".to_owned()),
            )],
        );
        assert_eq!(
            description.build(),
            Some(
                "**Paysite:**\n- [Big (Site)](https://babesource.com/paysites/1/a%20b/)".to_owned()
            )
        );
    }
}
