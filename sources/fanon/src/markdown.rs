use std::fmt::Write;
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

fn escape_syntax(input: &str) -> String {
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
    MARKDOWN_ORDERED_LIST.as_ref().map_or_else(
        || text.clone(),
        |re| re.replace_all(&text, r"$1\$2$3").into_owned(),
    )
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

pub(crate) fn escape_markdown(input: &str) -> String {
    escape_backticks(&escape_syntax(input))
}

pub(crate) fn encode_url(url: &str) -> String {
    url.replace(' ', "%20")
        .replace('(', "%28")
        .replace(')', "%29")
        .replace('`', "%60")
}

#[derive(Default)]
pub(crate) struct Builder {
    sections: Vec<String>,
    last_is_inline: bool,
}

impl Builder {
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
        let facts: Vec<String> = facts
            .iter()
            .flatten()
            .filter(|fact| !fact.trim().is_empty())
            .map(|fact| escape_markdown(fact.trim()))
            .collect();
        let joined = if facts.is_empty() {
            None
        } else {
            Some(facts.join(" · "))
        };
        self.add_inline(joined);
    }

    pub(crate) fn description(&mut self, text: Option<&str>) {
        self.add(text.map(|value| escape_markdown(value.trim())));
    }

    pub(crate) fn field(&mut self, label: &str, value: Option<&str>) {
        self.add_inline(
            value
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(|value| format!("**{}:** {}", escape_markdown(label), escape_markdown(value))),
        );
    }

    pub(crate) fn links(&mut self, links: &[(&str, Option<&str>)]) {
        let mut items = Vec::new();
        for (label, url) in links {
            let Some(url) = url.filter(|url| !url.trim().is_empty()) else {
                continue;
            };
            let mut item = String::new();
            let _formatted = write!(item, "- [{}]({})", escape_markdown(label), encode_url(url));
            items.push(item);
        }
        if !items.is_empty() {
            self.add(Some(format!("**Links:**\n{}", items.join("\n"))));
        }
    }

    pub(crate) fn build(self) -> Option<String> {
        (!self.sections.is_empty()).then(|| self.sections.join("\n\n"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes_markdown_syntax() {
        assert_eq!(
            escape_markdown("  *hello* `a` `b`"),
            r"\*hello\* \`a\` \`b`"
        );
        assert_eq!(
            escape_markdown("1. item\n# heading"),
            "1\\. item\n\\# heading"
        );
    }

    #[test]
    fn builds_info_description_and_link_sections() {
        let mut builder = Builder::default();
        builder.info(&[
            Some("5 episodes".to_owned()),
            Some("513111 views".to_owned()),
            None,
        ]);
        builder.description(Some("  We all know cupcakes.  "));
        builder.field("What if", Some("Rainbow Dash survived?"));
        builder.links(&[(
            "Adapted from",
            Some("https://en.wikipedia.org/wiki/My_Little_Pony:_Friendship_Is_Magic"),
        )]);
        assert_eq!(
            builder.build().as_deref(),
            Some(
                "5 episodes · 513111 views\n\nWe all know cupcakes.\n\n**What if:** Rainbow Dash survived?\n\n**Links:**\n- [Adapted from](https://en.wikipedia.org/wiki/My_Little_Pony:_Friendship_Is_Magic)"
            )
        );
    }
}
