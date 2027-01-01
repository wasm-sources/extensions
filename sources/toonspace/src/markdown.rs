pub(crate) fn description(text: Option<&str>) -> Option<String> {
    let escaped = text.map(str::trim).filter(|value| !value.is_empty())?;
    Some(escape_markdown(escaped))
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
    fn skips_blank_descriptions() {
        assert_eq!(description(None), None);
        assert_eq!(description(Some("   ")), None);
    }

    #[test]
    fn escapes_markdown_syntax() {
        assert_eq!(description(Some(" a * b ")).unwrap(), "a \\* b");
        assert_eq!(escape_markdown("# heading"), "\\# heading");
    }
}
