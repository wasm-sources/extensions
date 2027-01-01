#[must_use]
pub(crate) fn escape_markdown(input: &str) -> String {
    escape_backticks(&escape_markdown_syntax(input))
}

fn escape_markdown_syntax(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for (index, line) in input.split('\n').enumerate() {
        if index > 0 {
            out.push('\n');
        }
        let trimmed = line.trim_start_matches([' ', '\t']);
        let mut escaped = String::with_capacity(trimmed.len());
        for ch in trimmed.chars() {
            if matches!(ch, '\\' | '*' | '_' | '[' | ']' | '<') {
                escaped.push('\\');
            }
            escaped.push(ch);
        }
        out.push_str(&escape_block_prefix(&escaped));
    }
    out
}

fn escape_block_prefix(line: &str) -> String {
    if line.starts_with('>') {
        return format!("\\{line}");
    }
    let hashes = line.bytes().take_while(|byte| *byte == b'#').count();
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
            .all(|ch| matches!(ch, '-' | '=' | ':' | '|' | '~' | ' ' | '\t'))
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

fn escape_backticks(input: &str) -> String {
    let Some(last_tick) = input.rfind('`') else {
        return input.to_owned();
    };
    let mut out = String::with_capacity(input.len() + 2);
    for (index, ch) in input.char_indices() {
        if ch == '`' && index < last_tick {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

#[derive(Default)]
pub(crate) struct Description {
    parts: Vec<String>,
}

impl Description {
    pub(crate) fn field(&mut self, label: &str, value: Option<&str>) {
        let Some(value) = value.map(str::trim).filter(|value| !value.is_empty()) else {
            return;
        };
        self.parts.push(format!(
            "**{}:** {}",
            escape_markdown(label),
            escape_markdown(value)
        ));
    }

    #[must_use]
    pub(crate) fn build(self) -> Option<String> {
        if self.parts.is_empty() {
            None
        } else {
            Some(self.parts.join(" · "))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes_inline_and_block_markers() {
        assert_eq!(
            escape_markdown("[a] *b* _c_ <d>"),
            "\\[a\\] \\*b\\* \\_c\\_ \\<d>"
        );
        assert_eq!(escape_markdown("1. item"), "1\\. item");
        assert_eq!(escape_markdown("  # heading"), "\\# heading");
        assert_eq!(escape_markdown("a `b` c"), "a \\`b` c");
    }

    #[test]
    fn joins_fields_and_skips_blanks() {
        let mut description = Description::default();
        description.field("Parodies", Some(" game "));
        description.field("Characters", None);
        description.field("Languages", Some("   "));
        description.field("Pages", Some("62"));
        assert_eq!(
            description.build().as_deref(),
            Some("**Parodies:** game · **Pages:** 62")
        );
    }
}
