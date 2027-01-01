const INLINE_CHARS: [char; 6] = ['\\', '*', '_', '[', ']', '<'];

pub(crate) fn escape_markdown(input: &str) -> String {
    escape_backticks(&escape_syntax(input))
}

fn escape_syntax(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for (index, line) in input.split('\n').enumerate() {
        if index > 0 {
            out.push('\n');
        }
        escape_line(line.trim_start_matches([' ', '\t']), &mut out);
    }
    out
}

fn escape_line(line: &str, out: &mut String) {
    let chars: Vec<char> = line.chars().collect();
    let digits = chars
        .iter()
        .take_while(|character| character.is_ascii_digit())
        .count();
    let list_marker = (1..=9).contains(&digits)
        && matches!(chars.get(digits), Some('.' | ')'))
        && chars.get(digits + 1).is_none_or(char::is_ascii_whitespace);
    if block_start(&chars) || rule(&chars) {
        out.push('\\');
    }
    for (index, character) in chars.iter().enumerate() {
        if list_marker && index == digits {
            out.push('\\');
        }
        if INLINE_CHARS.contains(character) {
            out.push('\\');
        }
        out.push(*character);
    }
}

fn block_start(chars: &[char]) -> bool {
    let Some(first) = chars.first() else {
        return false;
    };
    let next = chars.get(1).copied();
    let spaced = |offset: usize| chars.get(offset).is_none_or(char::is_ascii_whitespace);
    match first {
        '>' => true,
        '#' => {
            let hashes = chars
                .iter()
                .take_while(|character| **character == '#')
                .count();
            hashes <= 6 && spaced(hashes)
        }
        '-' | '+' => spaced(1),
        '~' => next == Some('~') && chars.get(2) == Some(&'~'),
        _ => false,
    }
}

fn rule(chars: &[char]) -> bool {
    !chars.is_empty()
        && chars
            .iter()
            .all(|character| "-=:|~ \t".contains(*character))
}

fn escape_backticks(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(position) = rest.find('`') {
        out.push_str(&rest[..position]);
        let tail = &rest[position + 1..];
        if tail.contains('`') {
            out.push('\\');
        }
        out.push('`');
        rest = tail;
    }
    out.push_str(rest);
    out
}

#[derive(Default)]
pub(crate) struct MarkdownDescription {
    sections: Vec<String>,
    last_is_inline: bool,
}

impl MarkdownDescription {
    fn add_inline(mut self, text: Option<String>) -> Self {
        let Some(text) = text.filter(|text| !text.trim().is_empty()) else {
            return self;
        };
        if self.last_is_inline {
            if let Some(last) = self.sections.last_mut() {
                last.push_str(" · ");
                last.push_str(&text);
            }
        } else {
            self.sections.push(text);
        }
        self.last_is_inline = true;
        self
    }

    #[must_use]
    pub(crate) fn field(self, label: &str, value: &str) -> Self {
        let text = (!value.trim().is_empty()).then(|| {
            format!(
                "**{}:** {}",
                escape_markdown(label),
                escape_markdown(value.trim())
            )
        });
        self.add_inline(text)
    }

    #[must_use]
    pub(crate) fn fields(self, label: &str, values: &[&str]) -> Self {
        let joined = values
            .iter()
            .filter(|value| !value.trim().is_empty())
            .map(|value| value.trim())
            .collect::<Vec<_>>()
            .join(", ");
        self.field(label, &joined)
    }

    #[must_use]
    pub(crate) fn build(self) -> Option<String> {
        let text = self.sections.join("\n\n");
        (!text.is_empty()).then_some(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fields_share_one_line_and_drop_blanks() {
        assert_eq!(
            MarkdownDescription::default()
                .field("Cosplayer", "Sandu 69")
                .field("Character", "Illyasviel von Einzbern")
                .field("Published", "2026-12-06")
                .build()
                .unwrap(),
            "**Cosplayer:** Sandu 69 · **Character:** Illyasviel von Einzbern · **Published:** 2026-12-06"
        );
        assert_eq!(
            MarkdownDescription::default()
                .fields("Model", &["a", " ", "b"])
                .field("Series", "")
                .build()
                .unwrap(),
            "**Model:** a, b"
        );
    }

    #[test]
    fn escapes_markdown_syntax() {
        assert_eq!(escape_markdown("*a* [b] <c>"), "\\*a\\* \\[b\\] \\<c>");
        assert_eq!(escape_markdown("1. item"), "1\\. item");
    }
}
