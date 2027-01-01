pub(crate) struct Builder {
    sections: Vec<String>,
    last_is_inline: bool,
}

impl Builder {
    #[must_use]
    pub(crate) const fn new() -> Self {
        Self {
            sections: Vec::new(),
            last_is_inline: false,
        }
    }

    pub(crate) fn description(&mut self, text: Option<&str>) -> &mut Self {
        let text = text
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(escape_markdown);
        if let Some(text) = text {
            self.sections.push(text);
            self.last_is_inline = false;
        }
        self
    }

    pub(crate) fn field(&mut self, label: &str, value: Option<&str>) -> &mut Self {
        let text = value
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(|value| format!("**{}:** {}", escape_markdown(label), escape_markdown(value)));
        if let Some(text) = text {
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
        self
    }

    #[must_use]
    pub(crate) fn build(&self) -> Option<String> {
        let joined = self.sections.join("\n\n");
        (!joined.is_empty()).then_some(joined)
    }
}

fn escape_markdown(input: &str) -> String {
    escape_markdown_backticks(&escape_markdown_syntax(input))
}

fn escape_markdown_syntax(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for (index, line) in input.split('\n').enumerate() {
        if index > 0 {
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
    for (index, character) in input.char_indices() {
        if character == '`' && index < last_tick {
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
    fn a_description_and_a_field_are_separate_sections() {
        let mut builder = Builder::new();
        builder
            .description(Some("A synopsis."))
            .field("Publisher", Some("MSTORYHUB"));
        assert_eq!(
            builder.build().as_deref(),
            Some("A synopsis.\n\n**Publisher:** MSTORYHUB")
        );
    }

    #[test]
    fn a_field_alone_is_one_section() {
        let mut builder = Builder::new();
        builder
            .description(Some("  "))
            .field("Publisher", Some("X"));
        assert_eq!(builder.build().as_deref(), Some("**Publisher:** X"));
    }

    #[test]
    fn empty_builds_nothing() {
        assert_eq!(Builder::new().build(), None);
    }
}
