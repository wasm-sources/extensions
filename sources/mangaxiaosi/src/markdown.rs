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
}

impl MarkdownDescription {
    fn add(mut self, section: Option<String>) -> Self {
        let Some(section) = section.filter(|section| !section.trim().is_empty()) else {
            return self;
        };
        self.sections.push(section);
        self
    }

    #[must_use]
    pub(crate) fn description(self, text: Option<&str>) -> Self {
        self.add(text.map(|text| escape_markdown(text.trim())))
    }

    #[must_use]
    pub(crate) fn alt_titles(self, titles: &[String], label: &str) -> Self {
        let mut seen: Vec<&str> = Vec::new();
        for title in titles {
            let title = title.trim();
            if !title.is_empty() && !seen.contains(&title) {
                seen.push(title);
            }
        }
        if seen.is_empty() {
            return self;
        }
        let mut list = format!("**{}:**", escape_markdown(label));
        for title in seen {
            list.push_str("\n- ");
            list.push_str(&escape_markdown(title));
        }
        self.add(Some(list))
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
    fn escapes_markdown_syntax() {
        assert_eq!(escape_markdown("*a* [b] <c>"), "\\*a\\* \\[b\\] \\<c>");
        assert_eq!(escape_markdown("  indented"), "indented");
        assert_eq!(escape_markdown("1. item"), "1\\. item");
        assert_eq!(escape_markdown("---"), "\\---");
    }

    #[test]
    fn descriptions_and_alt_titles_join_with_blank_lines() {
        let built = MarkdownDescription::default()
            .description(Some("  first line\n"))
            .alt_titles(&[" second ".to_owned(), "second".to_owned()], "别名")
            .build();
        assert_eq!(built.as_deref(), Some("first line\n\n**别名:**\n- second"));
    }

    #[test]
    fn blank_descriptions_add_nothing() {
        assert_eq!(
            MarkdownDescription::default()
                .description(Some(" "))
                .build(),
            None
        );
    }
}
