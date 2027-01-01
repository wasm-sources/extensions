use std::sync::LazyLock;

use regex::Regex;

pub(crate) fn escape_markdown(input: &str) -> String {
    static INDENT: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"(?m)^[ \t]+").ok());
    static INLINE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"[\\*_\[\]<]").ok());
    static BLOCK: LazyLock<Option<Regex>> = LazyLock::new(|| {
        Regex::new(r"(?m)^(?:>|#{1,6}(?:[ \t\r\n]|$)|[-+](?:[ \t\r\n]|$)|~{3}|[-=:|~][-=:|~ \t]*$)")
            .ok()
    });
    static ORDERED: LazyLock<Option<Regex>> =
        LazyLock::new(|| Regex::new(r"(?m)^([0-9]{1,9})([.)])([ \t\r\n]|$)").ok());
    let text = INDENT.as_ref().map_or_else(
        || input.to_owned(),
        |re| re.replace_all(input, "").into_owned(),
    );
    let text = INLINE.as_ref().map_or_else(
        || text.clone(),
        |re| re.replace_all(&text, r"\$0").into_owned(),
    );
    let text = BLOCK.as_ref().map_or_else(
        || text.clone(),
        |re| re.replace_all(&text, r"\$0").into_owned(),
    );
    let text = ORDERED.as_ref().map_or_else(
        || text.clone(),
        |re| re.replace_all(&text, r"$1\$2$3").into_owned(),
    );
    escape_backticks(&text)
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

#[derive(Default)]
pub(crate) struct MarkdownDescription {
    sections: Vec<String>,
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
    }

    pub(crate) fn description(&mut self, text: Option<&str>) -> &mut Self {
        self.add(text.map(|text| escape_markdown(text.trim())));
        self
    }

    pub(crate) fn build(&self) -> Option<String> {
        (!self.sections.is_empty()).then(|| self.sections.join("\n\n"))
    }
}
