const SEPARATOR: &str = "---";

pub(crate) struct Builder {
    sections: Vec<String>,
    last_is_inline: bool,
}

impl Builder {
    pub(crate) const fn new() -> Self {
        Self {
            sections: Vec::new(),
            last_is_inline: false,
        }
    }

    fn add(&mut self, section: Option<String>) {
        let Some(text) = section.filter(|text| !text.trim().is_empty()) else {
            return;
        };
        self.sections.push(text);
        self.last_is_inline = false;
    }

    fn add_inline(&mut self, text: Option<String>) {
        let Some(text) = text.filter(|text| !text.trim().is_empty()) else {
            return;
        };
        match self.sections.last_mut() {
            Some(last) if self.last_is_inline => {
                last.push_str(" · ");
                last.push_str(&text);
            }
            _ => self.sections.push(text),
        }
        self.last_is_inline = true;
    }

    pub(crate) fn field(&mut self, label: &str, value: Option<String>) {
        self.add_inline(value.and_then(|value| {
            let value = value.trim();
            if value.is_empty() {
                None
            } else {
                Some(format!(
                    "**{}:** {}",
                    escape_markdown(label),
                    escape_markdown(value)
                ))
            }
        }));
    }

    pub(crate) fn field_list(&mut self, label: &str, values: &[String]) {
        let joined = values
            .iter()
            .filter(|value| !value.trim().is_empty())
            .map(|value| value.trim())
            .collect::<Vec<_>>()
            .join(", ");
        self.field(label, Some(joined));
    }

    pub(crate) fn links(&mut self, label: &str, links: &[(String, String)]) {
        let items = links
            .iter()
            .filter(|(_, url)| !url.trim().is_empty())
            .map(|(text, url)| format!("[{}]({})", escape_markdown(text), encode_url(url)))
            .collect::<Vec<_>>();
        self.add(markdown_list(label, &items));
    }

    pub(crate) fn alt_titles(&mut self, label: &str, titles: &[String]) {
        let mut seen: Vec<&str> = Vec::new();
        let mut items = Vec::new();
        for title in titles {
            let trimmed = title.trim();
            if !trimmed.is_empty() && !seen.contains(&trimmed) {
                seen.push(trimmed);
                items.push(format!("- {}", escape_markdown(trimmed)));
            }
        }
        if items.is_empty() {
            return;
        }
        let mut out = format!("**{}:**", escape_markdown(label));
        for item in items {
            out.push('\n');
            out.push_str(&item);
        }
        self.add(Some(out));
    }

    pub(crate) fn build(self) -> Option<String> {
        let mut kept: Vec<&str> = Vec::new();
        for section in &self.sections {
            if section == SEPARATOR && (kept.is_empty() || kept.last() == Some(&SEPARATOR)) {
                continue;
            }
            kept.push(section);
        }
        if kept.last() == Some(&SEPARATOR) {
            kept.pop();
        }
        if kept.is_empty() {
            None
        } else {
            Some(kept.join("\n\n"))
        }
    }
}

impl Default for Builder {
    fn default() -> Self {
        Self::new()
    }
}

fn markdown_list(label: &str, items: &[String]) -> Option<String> {
    let lines = items
        .iter()
        .filter(|item| !item.trim().is_empty())
        .cloned()
        .collect::<Vec<_>>();
    if lines.is_empty() {
        return None;
    }
    let mut out = format!("**{}:**", escape_markdown(label));
    for line in lines {
        out.push('\n');
        out.push_str("- ");
        out.push_str(&line);
    }
    Some(out)
}

pub(crate) fn escape_markdown(text: &str) -> String {
    escape_backticks(&escape_markdown_syntax(text))
}

fn escape_markdown_syntax(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for (index, line) in text.split('\n').enumerate() {
        if index > 0 {
            out.push('\n');
        }
        let line = line.trim_start_matches([' ', '\t']);
        let escaped: String = line
            .chars()
            .flat_map(|ch| {
                if matches!(ch, '\\' | '*' | '_' | '[' | ']' | '<') {
                    vec!['\\', ch]
                } else {
                    vec![ch]
                }
            })
            .collect();
        out.push_str(&escape_block_start(&escaped));
    }
    out
}

fn escape_block_start(line: &str) -> String {
    let bytes = line.as_bytes();
    let Some(&first) = bytes.first() else {
        return String::new();
    };
    if first == b'>' {
        return format!("\\{line}");
    }
    if first == b'#' {
        let hashes = bytes.iter().take_while(|&&byte| byte == b'#').count();
        if (1..=6).contains(&hashes)
            && (hashes == bytes.len()
                || line
                    .get(hashes..)
                    .is_some_and(|rest| rest.starts_with(char::is_whitespace)))
        {
            return format!("\\{line}");
        }
    }
    if matches!(first, b'-' | b'+')
        && (bytes.len() == 1
            || line
                .get(1..)
                .is_some_and(|rest| rest.starts_with(char::is_whitespace)))
    {
        return format!("\\{line}");
    }
    if line.starts_with("~~~") {
        return format!("\\{line}");
    }
    if matches!(first, b'-' | b'=' | b':' | b'|' | b'~')
        && line
            .bytes()
            .all(|byte| matches!(byte, b'-' | b'=' | b':' | b'|' | b'~' | b' ' | b'\t'))
    {
        return format!("\\{line}");
    }
    let digits = bytes
        .iter()
        .take_while(|byte| byte.is_ascii_digit())
        .count();
    if (1..=9).contains(&digits)
        && let Some(&marker) = bytes.get(digits)
        && matches!(marker, b'.' | b')')
        && (digits + 1 == bytes.len() || line[digits + 1..].starts_with(char::is_whitespace))
    {
        return format!("{}\\{}", &line[..digits], &line[digits..]);
    }
    line.to_owned()
}

fn escape_backticks(text: &str) -> String {
    let Some(last) = text.rfind('`') else {
        return text.to_owned();
    };
    let mut out = String::with_capacity(text.len());
    for (index, ch) in text.char_indices() {
        if ch == '`' && index < last {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

fn encode_url(url: &str) -> String {
    url.replace(' ', "%20")
        .replace('(', "%28")
        .replace(')', "%29")
        .replace('`', "%60")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fields_share_one_line_and_lists_start_a_section() {
        let mut builder = Builder::new();
        builder.field("Pages", Some("36".to_owned()));
        builder.field_list("Categories", &["Doujinshi".to_owned()]);
        builder.links(
            "Code",
            &[(
                "3Hentai #1".to_owned(),
                "https://3hentai.net/d/1".to_owned(),
            )],
        );
        assert_eq!(
            builder.build().as_deref(),
            Some(
                "**Pages:** 36 · **Categories:** Doujinshi\n\n**Code:**\n- [3Hentai #1](https://3hentai.net/d/1)"
            )
        );
    }

    #[test]
    fn brackets_are_escaped() {
        assert_eq!(escape_markdown("[KAROMIX] x"), "\\[KAROMIX\\] x");
        assert_eq!(escape_markdown("# title"), "\\# title");
        assert_eq!(escape_markdown("a*b_c"), "a\\*b\\_c");
    }
}
