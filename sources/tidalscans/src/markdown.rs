use std::collections::HashSet;

pub(crate) struct MarkdownDescription {
    sections: Vec<String>,
}

impl MarkdownDescription {
    #[must_use]
    pub(crate) const fn new() -> Self {
        Self {
            sections: Vec::new(),
        }
    }

    fn add(&mut self, section: Option<String>) {
        let Some(section) = section.filter(|s| !s.trim().is_empty()) else {
            return;
        };
        self.sections.push(section);
    }

    pub(crate) fn description(&mut self, text: Option<&str>) -> &mut Self {
        self.add(text.map(|text| escape_markdown(text.trim())));
        self
    }

    pub(crate) fn alt_titles(&mut self, titles: &[String], label: &str) -> &mut Self {
        let mut seen = HashSet::new();
        let items: Vec<String> = titles
            .iter()
            .map(|title| title.trim().to_owned())
            .filter(|title| !title.is_empty() && seen.insert(title.clone()))
            .map(|title| escape_markdown(&title))
            .collect();
        self.add(markdown_list(label, &items));
        self
    }

    pub(crate) fn links(&mut self, links: &[(String, String)], label: &str) -> &mut Self {
        let items: Vec<String> = links
            .iter()
            .filter(|(_, url)| !url.trim().is_empty())
            .map(|(text, url)| format!("[{}]({})", escape_markdown(text), encode_markdown_url(url)))
            .collect();
        self.add(markdown_list(label, &items));
        self
    }

    #[must_use]
    pub(crate) fn build(self) -> Option<String> {
        let joined = self.sections.join("\n\n");
        (!joined.is_empty()).then_some(joined)
    }
}

fn markdown_list(label: &str, items: &[String]) -> Option<String> {
    let lines: Vec<&str> = items
        .iter()
        .map(String::as_str)
        .filter(|line| !line.trim().is_empty())
        .collect();
    if lines.is_empty() {
        return None;
    }
    let mut out = format!("**{}:**", escape_markdown(label));
    for line in lines {
        out.push_str("\n- ");
        out.push_str(line);
    }
    Some(out)
}

fn encode_markdown_url(url: &str) -> String {
    url.replace(' ', "%20")
        .replace('(', "%28")
        .replace(')', "%29")
        .replace('`', "%60")
}

pub(crate) fn escape_markdown(input: &str) -> String {
    escape_markdown_backticks(&escape_markdown_syntax(input))
}

fn escape_markdown_syntax(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for (idx, line) in input.split('\n').enumerate() {
        if idx > 0 {
            out.push('\n');
        }
        let trimmed = line.trim_start_matches([' ', '\t']);
        let escaped_inline = escape_inline(trimmed);
        out.push_str(&escape_block_start(&escaped_inline));
    }
    out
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

fn escape_block_start(line: &str) -> String {
    if line.is_empty() {
        return String::new();
    }
    if line.starts_with('>') || line.starts_with("~~~") {
        return format!("\\{line}");
    }
    let hashes = line.bytes().take_while(|&b| b == b'#').count();
    if (1..=6).contains(&hashes) {
        let rest = &line[hashes..];
        if rest.is_empty() || rest.starts_with(char::is_whitespace) {
            return format!("\\{line}");
        }
    }
    if (line.starts_with('-') || line.starts_with('+'))
        && (line.len() == 1
            || line
                .get(1..)
                .is_some_and(|rest| rest.starts_with(char::is_whitespace)))
    {
        return format!("\\{line}");
    }
    if matches!(
        line.as_bytes().first(),
        Some(b'-' | b'=' | b':' | b'|' | b'~')
    ) && line
        .bytes()
        .all(|b| matches!(b, b'-' | b'=' | b':' | b'|' | b'~' | b' ' | b'\t'))
    {
        return format!("\\{line}");
    }
    let digits = line.bytes().take_while(u8::is_ascii_digit).count();
    if (1..=9).contains(&digits)
        && let Some((prefix, suffix)) = line.split_at_checked(digits)
        && let Some(rest) = suffix.strip_prefix(['.', ')'])
        && (rest.is_empty() || rest.starts_with(char::is_whitespace))
    {
        return format!("{prefix}\\{suffix}");
    }
    line.to_owned()
}

fn escape_markdown_backticks(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let chars: Vec<char> = input.chars().collect();
    for (idx, &ch) in chars.iter().enumerate() {
        if ch == '`' && chars.get(idx + 1..).is_some_and(|rest| rest.contains(&'`')) {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_description_with_alt_titles_and_links() {
        let mut builder = MarkdownDescription::new();
        builder
            .description(Some("Twenty years ago, he became a hero."))
            .alt_titles(&["다 때려치고 콜라 팝니다".to_owned()], "Alternative Names")
            .links(
                &[(
                    "Naver Webtoon".to_owned(),
                    "https://comic.naver.com/webtoon/list?titleId=852631".to_owned(),
                )],
                "Official",
            );
        assert_eq!(
            builder.build().as_deref(),
            Some(
                "Twenty years ago, he became a hero.\n\n**Alternative Names:**\n- 다 때려치고 콜라 팝니다\n\n**Official:**\n- [Naver Webtoon](https://comic.naver.com/webtoon/list?titleId=852631)"
            )
        );
    }

    #[test]
    fn escapes_markdown_and_dedupes_titles() {
        let mut builder = MarkdownDescription::new();
        builder
            .description(Some("  # heading  "))
            .alt_titles(&["A".to_owned(), " A ".to_owned(), String::new()], "Alt");
        assert_eq!(
            builder.build().as_deref(),
            Some("\\# heading\n\n**Alt:**\n- A")
        );
    }
}
