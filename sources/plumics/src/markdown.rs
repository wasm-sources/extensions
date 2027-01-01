use std::sync::LazyLock;

use regex::Regex;

static INDENT_RE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"(?m)^[ \t]+").ok());
static INLINE_RE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"[\\*_\[\]<]").ok());

pub(crate) struct Builder {
    sections: Vec<String>,
    last_is_inline: bool,
    last_is_rating: bool,
}

impl Builder {
    pub(crate) fn new() -> Self {
        Self {
            sections: Vec::new(),
            last_is_inline: false,
            last_is_rating: false,
        }
    }

    pub(crate) fn description(mut self, text: Option<&str>) -> Self {
        let Some(text) = text.map(str::trim).filter(|text| !text.is_empty()) else {
            return self;
        };
        self.sections.push(escape_markdown(text));
        self.last_is_inline = false;
        self.last_is_rating = false;
        self
    }

    pub(crate) fn build(self) -> Option<String> {
        let joined = self.sections.join("\n\n");
        (!joined.is_empty()).then_some(joined)
    }
}

pub(crate) fn escape_markdown(text: &str) -> String {
    let unindented = INDENT_RE.as_ref().map_or_else(
        || text.to_owned(),
        |regex| regex.replace_all(text, "").into_owned(),
    );
    let inline = INLINE_RE.as_ref().map_or_else(
        || unindented.clone(),
        |regex| regex.replace_all(&unindented, "\\$0").into_owned(),
    );
    escape_block_markers(&escape_backticks(&inline))
}

fn escape_block_markers(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for (index, line) in text.split('\n').enumerate() {
        if index > 0 {
            out.push('\n');
        }
        out.push_str(&escape_line_start(line));
    }
    out
}

fn escape_line_start(line: &str) -> String {
    if line.starts_with('>') {
        return format!("\\{line}");
    }
    let hashes = line
        .chars()
        .take_while(|character| *character == '#')
        .count();
    if (1..=6).contains(&hashes) {
        let rest = &line[hashes..];
        if rest.is_empty() || rest.starts_with(char::is_whitespace) {
            return format!("\\{line}");
        }
    }
    for marker in ['-', '+'] {
        if let Some(rest) = line.strip_prefix(marker)
            && (rest.is_empty() || rest.starts_with(char::is_whitespace))
        {
            return format!("\\{line}");
        }
    }
    if line.starts_with("~~~") {
        return format!("\\{line}");
    }
    if !line.is_empty()
        && line
            .chars()
            .all(|character| matches!(character, '-' | '=' | ':' | '|' | '~' | ' ' | '\t'))
    {
        return format!("\\{line}");
    }
    let digits = line.chars().take_while(char::is_ascii_digit).count();
    if (1..=9).contains(&digits) {
        let rest = &line[digits..];
        if let Some(marker @ ('.' | ')')) = rest.chars().next() {
            let after = &rest[marker.len_utf8()..];
            if after.is_empty() || after.starts_with(char::is_whitespace) {
                return format!("{}\\{}{}", &line[..digits], marker, after);
            }
        }
    }
    line.to_owned()
}

fn escape_backticks(text: &str) -> String {
    let mut remaining = text.matches('`').count();
    let mut out = String::with_capacity(text.len());
    for character in text.chars() {
        if character == '`' {
            remaining -= 1;
            if remaining > 0 {
                out.push('\\');
            }
        }
        out.push(character);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::escape_markdown;

    #[test]
    fn escapes_markdown_in_plain_text() {
        assert_eq!(escape_markdown("a *b* [c] <d>"), "a \\*b\\* \\[c\\] \\<d>");
        assert_eq!(escape_markdown("- item\n# head"), "\\- item\n\\# head");
        assert_eq!(escape_markdown("1. item"), "1\\. item");
        assert_eq!(escape_markdown("---"), "\\---");
        assert_eq!(escape_markdown("  indented"), "indented");
        assert_eq!(
            escape_markdown("one `two` three `four"),
            "one \\`two\\` three `four"
        );
    }
}
