const SEPARATOR: &str = "---";

#[derive(Default)]
pub(crate) struct MarkdownDescription {
    sections: Vec<String>,
    last_is_inline: bool,
}

impl MarkdownDescription {
    #[must_use]
    pub(crate) fn new() -> Self {
        Self::default()
    }

    fn add_inline(&mut self, text: Option<String>) -> &mut Self {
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

    pub(crate) fn description(&mut self, text: Option<&str>) -> &mut Self {
        let escaped = text.map(|text| escape_markdown(text.trim()));
        match escaped {
            Some(escaped) if !escaped.trim().is_empty() => {
                self.sections.push(escaped);
                self.last_is_inline = false;
            }
            _ => {}
        }
        self
    }

    pub(crate) fn info(&mut self, facts: &[Option<String>]) -> &mut Self {
        let joined = facts
            .iter()
            .flatten()
            .map(|fact| escape_markdown(fact.trim()))
            .filter(|fact| !fact.is_empty())
            .collect::<Vec<_>>()
            .join(" · ");
        if joined.is_empty() {
            return self;
        }
        self.add_inline(Some(joined))
    }

    #[must_use]
    pub(crate) fn build(&self) -> Option<String> {
        let mut kept: Vec<&String> = Vec::new();
        for section in &self.sections {
            if section == SEPARATOR
                && (kept.is_empty() || kept.last().is_some_and(|s| *s == SEPARATOR))
            {
                continue;
            }
            kept.push(section);
        }
        if kept.last().is_some_and(|section| *section == SEPARATOR) {
            kept.pop();
        }
        let joined = kept
            .iter()
            .map(|section| section.as_str())
            .collect::<Vec<_>>()
            .join("\n\n");
        Some(joined).filter(|text| !text.is_empty())
    }
}

#[must_use]
pub(crate) fn escape_markdown(text: &str) -> String {
    let stripped: Vec<String> = text
        .lines()
        .map(|line| line.trim_start_matches([' ', '\t']).to_owned())
        .collect();
    let mut out = String::with_capacity(text.len());
    for (index, line) in stripped.iter().enumerate() {
        if index > 0 {
            out.push('\n');
        }
        out.push_str(&escape_line(line));
    }
    escape_backticks(&out)
}

fn escape_line(line: &str) -> String {
    let escaped = escape_inline(line);
    match block_marker(&escaped) {
        Some(position) => {
            let mut out = escaped;
            out.insert(position, '\\');
            out
        }
        None => escaped,
    }
}

fn escape_inline(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    for ch in line.chars() {
        if matches!(ch, '\\' | '*' | '_' | '[' | ']' | '<') {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

fn block_marker(line: &str) -> Option<usize> {
    let bytes = line.as_bytes();
    let first = *bytes.first()?;
    let rest_is_space = |index: usize| bytes.get(index).is_none_or(u8::is_ascii_whitespace);
    if first == b'>' {
        return Some(0);
    }
    if first == b'#' {
        let hashes = bytes.iter().take_while(|byte| **byte == b'#').count();
        if hashes <= 6 && rest_is_space(hashes) {
            return Some(0);
        }
    }
    if (first == b'-' || first == b'+') && rest_is_space(1) {
        return Some(0);
    }
    if line.starts_with("~~~") {
        return Some(0);
    }
    if b"-=:|~".contains(&first) && bytes.iter().all(|byte| b"-=:|~ \t".contains(byte)) {
        return Some(0);
    }
    let digits = bytes
        .iter()
        .take_while(|byte| byte.is_ascii_digit())
        .count();
    if (1..=9).contains(&digits)
        && let Some(marker) = bytes.get(digits)
        && (*marker == b'.' || *marker == b')')
        && rest_is_space(digits + 1)
    {
        return Some(digits);
    }
    None
}

fn escape_backticks(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    for (index, ch) in chars.iter().enumerate() {
        if *ch == '`'
            && chars
                .get(index + 1..)
                .is_some_and(|rest| rest.contains(&'`'))
        {
            out.push('\\');
        }
        out.push(*ch);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escaping_protects_markdown_syntax() {
        assert_eq!(escape_markdown("- item"), "\\- item");
        assert_eq!(escape_markdown("1. first"), "1\\. first");
        assert_eq!(escape_markdown("*bold*"), "\\*bold\\*");
    }

    #[test]
    fn empty_sections_add_nothing() {
        let mut builder = MarkdownDescription::new();
        builder.description(Some("   "));
        builder.info(&[None, Some(String::new())]);
        assert_eq!(builder.build(), None);
    }
}
