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
    let indented = MARKDOWN_INDENT.as_ref().map_or_else(
        || input.to_owned(),
        |regex| regex.replace_all(input, "").into_owned(),
    );
    let inline = MARKDOWN_INLINE.as_ref().map_or_else(
        || indented.clone(),
        |regex| regex.replace_all(&indented, r"\$0").into_owned(),
    );
    let blocks = MARKDOWN_BLOCK_START.as_ref().map_or_else(
        || inline.clone(),
        |regex| regex.replace_all(&inline, r"\$0").into_owned(),
    );
    let ordered = MARKDOWN_ORDERED_LIST.as_ref().map_or_else(
        || blocks.clone(),
        |regex| regex.replace_all(&blocks, r"$1\$2$3").into_owned(),
    );
    escape_backticks(&ordered)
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
    fn add_inline(&mut self, text: Option<String>) {
        let Some(text) = text else {
            return;
        };
        if text.trim().is_empty() {
            return;
        }
        match (false, self.last_is_inline) {
            (true, _) => {
                if let Some(last) = self.sections.last_mut() {
                    last.push('\n');
                    last.push_str(&text);
                }
            }
            (false, true) => {
                if let Some(last) = self.sections.last_mut() {
                    last.push_str(" · ");
                    last.push_str(&text);
                }
            }
            (false, false) => self.sections.push(text),
        }
        self.last_is_inline = true;
    }

    pub(crate) fn info(&mut self, facts: &[Option<&str>]) {
        let joined = facts
            .iter()
            .flatten()
            .filter(|fact| !fact.trim().is_empty())
            .map(|fact| escape_markdown(fact.trim()))
            .collect::<Vec<_>>()
            .join(" · ");
        self.add_inline(Some(joined));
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
    use super::escape_markdown;

    #[test]
    fn markdown_syntax_is_escaped() {
        assert_eq!(escape_markdown("[Fanbox] a_b"), r"\[Fanbox\] a\_b");
    }
}
