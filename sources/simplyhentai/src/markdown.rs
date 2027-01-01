pub(crate) struct MarkdownBuilder {
    sections: Vec<String>,
    last_is_inline: bool,
}

impl MarkdownBuilder {
    #[must_use]
    pub(crate) const fn new() -> Self {
        Self {
            sections: Vec::new(),
            last_is_inline: false,
        }
    }

    fn add(&mut self, section: Option<String>) {
        let Some(section) = section.filter(|value| !value.trim().is_empty()) else {
            return;
        };
        self.sections.push(section);
        self.last_is_inline = false;
    }

    fn add_inline(&mut self, text: Option<String>) {
        let Some(text) = text.filter(|value| !value.trim().is_empty()) else {
            return;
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
    }

    pub(crate) fn description(&mut self, text: Option<&str>) -> &mut Self {
        self.add(text.map(str::trim).map(escape_markdown));
        self
    }

    pub(crate) fn field(&mut self, label: &str, values: &[String]) -> &mut Self {
        let joined = values
            .iter()
            .filter(|value| !value.trim().is_empty())
            .map(|value| value.trim())
            .collect::<Vec<_>>()
            .join(", ");
        let value = (!joined.is_empty()).then(|| {
            format!(
                "**{}:** {}",
                escape_markdown(label),
                escape_markdown(&joined)
            )
        });
        self.add_inline(value);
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

#[must_use]
pub(crate) fn escape_markdown(input: &str) -> String {
    let syntax = escape_markdown_syntax(input);
    escape_markdown_backticks(&syntax)
}

fn escape_markdown_syntax(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for (idx, line) in input.split('\n').enumerate() {
        if idx > 0 {
            out.push('\n');
        }
        let trimmed = line.trim_start_matches([' ', '\t']);
        let mut escaped = String::with_capacity(trimmed.len());
        for character in trimmed.chars() {
            if matches!(character, '\\' | '*' | '_' | '[' | ']' | '<') {
                escaped.push('\\');
            }
            escaped.push(character);
        }
        out.push_str(&escape_block_prefix(&escaped));
    }
    out
}

fn escape_block_prefix(line: &str) -> String {
    if line.starts_with('>') {
        return format!("\\{line}");
    }
    let hashes = line.bytes().take_while(|&byte| byte == b'#').count();
    if (1..=6).contains(&hashes) {
        let rest = &line[hashes..];
        if rest.is_empty() || rest.starts_with(char::is_whitespace) {
            return format!("\\{line}");
        }
    }
    if let Some(first) = line.chars().next()
        && matches!(first, '-' | '+')
    {
        let rest = &line[first.len_utf8()..];
        if rest.is_empty() || rest.starts_with(char::is_whitespace) {
            return format!("\\{line}");
        }
    }
    if line.starts_with("~~~") {
        return format!("\\{line}");
    }
    if let Some(first) = line.chars().next()
        && matches!(first, '-' | '=' | ':' | '|' | '~')
        && line
            .chars()
            .all(|character| matches!(character, '-' | '=' | ':' | '|' | '~' | ' ' | '\t'))
    {
        return format!("\\{line}");
    }
    let digits = line.bytes().take_while(u8::is_ascii_digit).count();
    if (1..=9).contains(&digits) {
        let rest = &line[digits..];
        if let Some(marker) = rest.chars().next()
            && matches!(marker, '.' | ')')
        {
            let after = &rest[1..];
            if after.is_empty() || after.starts_with(char::is_whitespace) {
                return format!("{}\\{rest}", &line[..digits]);
            }
        }
    }
    line.to_owned()
}

fn escape_markdown_backticks(input: &str) -> String {
    let Some(last_tick) = input.rfind('`') else {
        return input.to_owned();
    };
    let mut out = String::with_capacity(input.len() + 2);
    for (idx, character) in input.char_indices() {
        if character == '`' && idx < last_tick {
            out.push('\\');
        }
        out.push(character);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_fields_on_one_inline_line() {
        let mut builder = MarkdownBuilder::new();
        builder.description(None);
        builder.field("Series", &["To Love Ru".to_owned()]);
        builder.field("Characters", &["golden darkness".to_owned()]);
        assert_eq!(
            builder.build().unwrap(),
            "**Series:** To Love Ru · **Characters:** golden darkness"
        );
    }

    #[test]
    fn skips_blank_fields_and_descriptions() {
        let mut builder = MarkdownBuilder::new();
        builder.description(Some("   "));
        builder.field("Characters", &[]);
        assert_eq!(builder.build(), None);
    }

    #[test]
    fn escapes_markdown_syntax() {
        assert_eq!(escape_markdown("a * b"), "a \\* b");
        assert_eq!(escape_markdown("# heading"), "\\# heading");
    }
}
