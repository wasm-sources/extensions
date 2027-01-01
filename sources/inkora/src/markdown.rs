pub(crate) fn escape_markdown(text: &str) -> String {
    escape_markdown_backticks(&escape_markdown_syntax(text))
}

fn escape_markdown_syntax(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for (index, line) in text.split('\n').enumerate() {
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
        out.push_str(&escape_markdown_block_line(&escaped));
    }
    out
}

fn escape_markdown_block_line(line: &str) -> String {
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
            && bytes.get(hashes).is_none_or(|_| {
                line.get(hashes..)
                    .is_some_and(|rest| rest.starts_with(char::is_whitespace))
            })
        {
            return format!("\\{line}");
        }
    }
    if matches!(first, b'-' | b'+')
        && bytes.get(1).is_none_or(|_| {
            line.get(1..)
                .is_some_and(|rest| rest.starts_with(char::is_whitespace))
        })
    {
        return format!("\\{line}");
    }
    if line.starts_with("~~~") {
        return format!("\\{line}");
    }
    if matches!(first, b'-' | b'=' | b':' | b'|' | b'~')
        && bytes
            .iter()
            .all(|&byte| matches!(byte, b'-' | b'=' | b':' | b'|' | b'~' | b' ' | b'\t'))
    {
        return format!("\\{line}");
    }
    let digits = bytes
        .iter()
        .take_while(|&&byte| byte.is_ascii_digit())
        .count();
    if (1..=9).contains(&digits)
        && matches!(bytes.get(digits), Some(b'.' | b')'))
        && bytes
            .get(digits + 1)
            .is_none_or(|_| line[digits + 1..].starts_with(char::is_whitespace))
    {
        return format!("{}\\{}", &line[..digits], &line[digits..]);
    }
    line.to_owned()
}

fn escape_markdown_backticks(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(position) = rest.find('`') {
        out.push_str(&rest[..position]);
        rest = &rest[position + 1..];
        if rest.contains('`') {
            out.push('\\');
        }
        out.push('`');
    }
    out.push_str(rest);
    out
}

pub(crate) struct Sections {
    parts: Vec<String>,
    last_is_inline: bool,
    last_is_rating: bool,
}

impl Sections {
    pub(crate) fn new() -> Self {
        Self {
            parts: Vec::new(),
            last_is_inline: false,
            last_is_rating: false,
        }
    }

    pub(crate) fn add(&mut self, section: Option<&str>) {
        let Some(section) = section.filter(|section| !section.trim().is_empty()) else {
            return;
        };
        self.parts.push(section.to_owned());
        self.last_is_inline = false;
        self.last_is_rating = false;
    }

    pub(crate) fn rating(&mut self, text: &str) {
        if text.trim().is_empty() {
            return;
        }
        self.parts.push(text.to_owned());
        self.last_is_inline = false;
        self.last_is_rating = true;
    }

    fn add_inline(&mut self, text: &str) {
        if text.trim().is_empty() {
            return;
        }
        if self.last_is_rating {
            if let Some(last) = self.parts.last_mut() {
                last.push('\n');
                last.push_str(text);
            }
        } else if self.last_is_inline {
            if let Some(last) = self.parts.last_mut() {
                last.push_str(" · ");
                last.push_str(text);
            }
        } else {
            self.parts.push(text.to_owned());
        }
        self.last_is_inline = true;
        self.last_is_rating = false;
    }

    pub(crate) fn info(&mut self, facts: &[Option<String>]) {
        let joined = facts
            .iter()
            .flatten()
            .filter(|fact| !fact.trim().is_empty())
            .map(|fact| escape_markdown(fact.trim()))
            .collect::<Vec<_>>()
            .join(" · ");
        self.add_inline(&joined);
    }

    pub(crate) fn alt_titles(&mut self, titles: &[String]) {
        let mut distinct: Vec<&str> = Vec::new();
        for title in titles {
            let trimmed = title.trim();
            if trimmed.is_empty() || distinct.contains(&trimmed) {
                continue;
            }
            distinct.push(trimmed);
        }
        if distinct.is_empty() {
            return;
        }
        let lines: Vec<String> = distinct
            .iter()
            .map(|title| format!("- {}", escape_markdown(title)))
            .collect();
        self.add(Some(&format!(
            "**Alternative Names:**\n{}",
            lines.join("\n")
        )));
    }

    pub(crate) fn build(self) -> Option<String> {
        let joined = self.parts.join("\n\n");
        (!joined.is_empty()).then_some(joined)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn joins_rating_and_info_on_one_line() {
        let mut sections = Sections::new();
        sections.rating("★★★★☆ 8.45 (48540)");
        sections.info(&[Some("2018".to_owned())]);
        sections.add(Some("synopsis"));
        assert_eq!(
            sections.build().as_deref(),
            Some("★★★★☆ 8.45 (48540)\n2018\n\nsynopsis")
        );
    }

    #[test]
    fn escapes_markdown_syntax() {
        assert_eq!(
            escape_markdown("*Source: VIZ Media*"),
            r"\*Source: VIZ Media\*"
        );
        assert_eq!(escape_markdown("# heading"), r"\# heading");
        assert_eq!(escape_markdown("plain"), "plain");
    }

    #[test]
    fn lists_alternative_titles_without_blanks_or_repeats() {
        let mut sections = Sections::new();
        sections.alt_titles(&[
            "A".to_owned(),
            " ".to_owned(),
            "A".to_owned(),
            "B".to_owned(),
        ]);
        assert_eq!(
            sections.build().as_deref(),
            Some("**Alternative Names:**\n- A\n- B")
        );
    }
}
