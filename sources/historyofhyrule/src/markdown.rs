use std::sync::LazyLock;

use regex::Regex;

static MARKDOWN_INDENT: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"(?m)^[ \t]+").ok());
static MARKDOWN_INLINE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"[\\*_\[\]<]").ok());

fn escape_inline(text: &str) -> String {
    MARKDOWN_INLINE.as_ref().map_or_else(
        || text.to_owned(),
        |re| re.replace_all(text, "\\$0").into_owned(),
    )
}

fn line_is_block(line: &str) -> Option<usize> {
    let bytes = line.as_bytes();
    let first = *bytes.first()?;
    if first == b'>' {
        return Some(0);
    }
    if matches!(first, b'-' | b'+') && (bytes.len() == 1 || bytes.get(1)?.is_ascii_whitespace()) {
        return Some(0);
    }
    if first == b'#' {
        let count = bytes.iter().take_while(|b| **b == b'#').count();
        if (1..=6).contains(&count) && bytes.get(count).is_none_or(u8::is_ascii_whitespace) {
            return Some(0);
        }
    }
    if line.starts_with("~~~") {
        return Some(0);
    }
    if matches!(first, b'-' | b'=' | b':' | b'|' | b'~')
        && bytes
            .iter()
            .all(|b| matches!(b, b'-' | b'=' | b':' | b'|' | b'~' | b' ' | b'\t'))
    {
        return Some(0);
    }
    let digits = bytes.iter().take_while(|b| b.is_ascii_digit()).count();
    if (1..=9).contains(&digits)
        && let Some(marker) = bytes.get(digits)
        && matches!(marker, b'.' | b')')
        && bytes
            .get(digits + 1)
            .copied()
            .is_none_or(|b| b.is_ascii_whitespace())
    {
        return Some(digits);
    }
    None
}

fn escape_block(line: &str) -> String {
    let Some(index) = line_is_block(line) else {
        return line.to_owned();
    };
    let mut out = String::with_capacity(line.len() + 1);
    out.push_str(&line[..index]);
    out.push('\\');
    out.push_str(&line[index..]);
    out
}

fn escape_backticks(text: &str) -> String {
    let positions: Vec<usize> = text
        .char_indices()
        .filter(|(_, ch)| *ch == '`')
        .map(|(index, _)| index)
        .collect();
    if positions.len() < 2 {
        return text.to_owned();
    }
    let Some(&last) = positions.last() else {
        return text.to_owned();
    };
    let mut out = String::with_capacity(text.len() + positions.len());
    for (index, ch) in text.char_indices() {
        if ch == '`' && index < last {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

#[must_use]
pub(crate) fn escape_markdown(text: &str) -> String {
    let without_indent = MARKDOWN_INDENT.as_ref().map_or_else(
        || text.to_owned(),
        |re| re.replace_all(text, "").into_owned(),
    );
    let escaped = without_indent
        .split('\n')
        .map(|line| escape_block(&escape_inline(line)))
        .collect::<Vec<_>>()
        .join("\n");
    escape_backticks(&escaped)
}

#[derive(Default)]
pub(crate) struct MarkdownBuilder {
    sections: Vec<String>,
    last_inline: bool,
}

impl MarkdownBuilder {
    fn add_inline(&mut self, text: Option<String>) {
        let Some(text) = text
            .map(|text| text.trim().to_owned())
            .filter(|text| !text.is_empty())
        else {
            return;
        };
        if self.last_inline
            && let Some(last) = self.sections.last_mut()
        {
            last.push_str(" · ");
            last.push_str(&text);
        } else {
            self.sections.push(text);
        }
        self.last_inline = true;
    }

    #[must_use]
    pub(crate) fn info(mut self, fact: Option<&str>) -> Self {
        let text = fact
            .map(str::trim)
            .filter(|fact| !fact.is_empty())
            .map(escape_markdown);
        self.add_inline(text);
        self
    }

    #[must_use]
    pub(crate) fn field(mut self, label: &str, value: &str) -> Self {
        let value = value.trim();
        let text = if value.is_empty() {
            None
        } else {
            Some(format!(
                "**{}:** {}",
                escape_markdown(label),
                escape_markdown(value)
            ))
        };
        self.add_inline(text);
        self
    }

    #[must_use]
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
    fn escapes_inline_syntax() {
        assert_eq!(escape_markdown("a *b* [c] <d>"), "a \\*b\\* \\[c\\] \\<d>");
    }

    #[test]
    fn escapes_block_starts() {
        assert_eq!(escape_markdown("# heading"), "\\# heading");
        assert_eq!(escape_markdown("- item"), "\\- item");
        assert_eq!(escape_markdown("1. item"), "1\\. item");
        assert_eq!(escape_markdown("---"), "\\---");
    }

    #[test]
    fn builder_joins_info_and_fields_on_one_line() {
        let built = MarkdownBuilder::default()
            .info(Some("English"))
            .field("Publisher", "One Pack")
            .field("Length", "192")
            .build();
        assert_eq!(
            built.as_deref(),
            Some("English · **Publisher:** One Pack · **Length:** 192")
        );
    }

    #[test]
    fn builder_returns_none_when_empty() {
        assert_eq!(MarkdownBuilder::default().build(), None);
    }
}
