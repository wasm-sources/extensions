const SEPARATOR: &str = "---";

#[derive(Default)]
pub(crate) struct MarkdownDescription {
    sections: Vec<String>,
}

impl MarkdownDescription {
    #[must_use]
    pub(crate) fn new() -> Self {
        Self::default()
    }

    fn add(&mut self, section: Option<&str>) -> &mut Self {
        let Some(section) = section.filter(|text| !text.trim().is_empty()) else {
            return self;
        };
        self.sections.push(section.to_owned());
        self
    }

    pub(crate) fn description(&mut self, text: Option<&str>) -> &mut Self {
        let escaped = text.map(|text| escape_markdown(text.trim()));
        self.add(escaped.as_deref())
    }

    pub(crate) fn alt_titles(&mut self, titles: &[String], label: &str) -> &mut Self {
        let mut seen = std::collections::HashSet::new();
        let items: Vec<String> = titles
            .iter()
            .map(|title| title.trim())
            .filter(|title| !title.is_empty())
            .filter(|title| seen.insert((*title).to_owned()))
            .map(escape_markdown)
            .collect();
        if items.is_empty() {
            return self;
        }
        let section = format!(
            "**{}:**\n{}",
            escape_markdown(label),
            items
                .iter()
                .map(|item| format!("- {item}"))
                .collect::<Vec<_>>()
                .join("\n")
        );
        self.add(Some(&section))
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
        let escaped = escape_inline(line);
        match block_marker(&escaped) {
            Some(position) => {
                let mut escaped = escaped;
                escaped.insert(position, '\\');
                out.push_str(&escaped);
            }
            None => out.push_str(&escaped),
        }
    }
    escape_backticks(&out)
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
    fn builder_joins_description_and_alternate_titles() {
        let mut builder = MarkdownDescription::new();
        builder.description(Some("Story")).alt_titles(
            &["Português: Um".to_owned(), "Inglês: Two".to_owned()],
            "Alternative Names",
        );
        assert_eq!(
            builder.build().unwrap(),
            "Story\n\n**Alternative Names:**\n- Português: Um\n- Inglês: Two"
        );
    }

    #[test]
    fn blank_sections_are_dropped() {
        let mut builder = MarkdownDescription::new();
        builder
            .description(Some("  "))
            .alt_titles(&[], "Alternative Names");
        assert_eq!(builder.build(), None);
    }

    #[test]
    fn escaping_protects_markdown_syntax() {
        assert_eq!(escape_markdown("a *b* [c]"), "a \\*b\\* \\[c\\]");
        assert_eq!(escape_markdown("- item"), "\\- item");
        assert_eq!(escape_markdown("# head"), "\\# head");
        assert_eq!(escape_markdown("1. step"), "1\\. step");
    }
}
