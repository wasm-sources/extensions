const MARKDOWN_INLINE: [char; 6] = ['\\', '*', '_', '[', ']', '<'];

pub(crate) fn escape(text: &str) -> String {
    let dedented = text
        .split('\n')
        .map(|line| line.trim_start_matches([' ', '\t']))
        .collect::<Vec<_>>()
        .join("\n");
    let mut inline = String::with_capacity(dedented.len());
    for character in dedented.chars() {
        if MARKDOWN_INLINE.contains(&character) {
            inline.push('\\');
        }
        inline.push(character);
    }
    escape_backticks(&escape_blocks(&inline))
}

fn escape_blocks(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for (index, line) in text.split('\n').enumerate() {
        if index > 0 {
            out.push('\n');
        }
        escape_block_line(line, &mut out);
    }
    out
}

fn escape_block_line(line: &str, out: &mut String) {
    let characters: Vec<char> = line.chars().collect();
    let hashes = characters.iter().take_while(|c| **c == '#').count();
    let digits = characters.iter().take_while(|c| c.is_ascii_digit()).count();
    let block = matches!(characters.first(), Some('>'))
        || ((1..=6).contains(&hashes) && characters.get(hashes).is_none_or(|c| c.is_whitespace()))
        || (matches!(characters.first(), Some('-' | '+'))
            && characters.get(1).is_none_or(|c| c.is_whitespace()))
        || line.starts_with("~~~")
        || is_rule(&characters);
    if block {
        out.push('\\');
        out.push_str(line);
        return;
    }
    let ordered = digits > 0
        && digits <= 9
        && matches!(characters.get(digits), Some('.' | ')'))
        && characters.get(digits + 1).is_none_or(|c| c.is_whitespace());
    for (index, character) in characters.iter().enumerate() {
        if ordered && index == digits {
            out.push('\\');
        }
        out.push(*character);
    }
}

fn is_rule(characters: &[char]) -> bool {
    !characters.is_empty()
        && characters
            .iter()
            .all(|character| "-=:|~ \t".contains(*character))
}

fn escape_backticks(text: &str) -> String {
    let characters: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    for (index, character) in characters.iter().enumerate() {
        if *character == '`'
            && characters
                .get(index + 1..)
                .is_some_and(|rest| rest.contains(&'`'))
        {
            out.push('\\');
        }
        out.push(*character);
    }
    out
}

pub(crate) struct MarkdownDescription {
    sections: Vec<String>,
}

impl MarkdownDescription {
    #[must_use]
    pub(crate) fn builder() -> Self {
        Self {
            sections: Vec::new(),
        }
    }

    #[must_use]
    fn add(mut self, section: Option<String>) -> Self {
        if let Some(section) = section
            && !section.trim().is_empty()
        {
            self.sections.push(section);
        }
        self
    }

    #[must_use]
    pub(crate) fn description_text(self, text: Option<&str>) -> Self {
        self.add(text.map(|text| escape(text.trim())))
    }

    #[must_use]
    pub(crate) fn alt_titles<'a>(self, titles: impl IntoIterator<Item = &'a str>) -> Self {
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
        let mut list = format!("**{}:**", escape("Alternative Names"));
        for title in seen {
            list.push_str("\n- ");
            list.push_str(&escape(title));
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
    use super::{MarkdownDescription, escape};

    #[test]
    fn escapes_markdown_syntax() {
        assert_eq!(escape("# title"), "\\# title");
        assert_eq!(escape("a *b* [c]"), "a \\*b\\* \\[c\\]");
        assert_eq!(escape("1. item"), "1\\. item");
        assert_eq!(escape("> quote"), "\\> quote");
        assert_eq!(escape("  indented"), "indented");
        assert_eq!(escape("`a`"), "\\`a`");
    }

    #[test]
    fn builds_sections_in_order() {
        let description = MarkdownDescription::builder()
            .description_text(Some("  synopsis  "))
            .alt_titles(["Alt", "Alt", "Other"])
            .build();
        assert_eq!(
            description.as_deref(),
            Some("synopsis\n\n**Alternative Names:**\n- Alt\n- Other")
        );
    }

    #[test]
    fn empty_input_builds_nothing() {
        let description = MarkdownDescription::builder()
            .description_text(Some("   "))
            .alt_titles(Vec::<&str>::new())
            .build();
        assert!(description.is_none());
    }
}
