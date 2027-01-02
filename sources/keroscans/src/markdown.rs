use std::sync::LazyLock;

use regex::Regex;

static INDENT: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"(?m)^[ \t]+").ok());
static INLINE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"[\\*_\[\]<]").ok());

pub(crate) fn escape_markdown(text: &str) -> String {
    let unindented = INDENT.as_ref().map_or_else(
        || text.to_owned(),
        |re| re.replace_all(text, "").into_owned(),
    );
    let inlined = INLINE.as_ref().map_or_else(
        || unindented.clone(),
        |re| {
            re.replace_all(&unindented, |caps: &regex::Captures<'_>| {
                format!("\\{}", &caps[0])
            })
            .into_owned()
        },
    );
    escape_backticks(&escape_block_starts(&inlined))
}

fn escape_backticks(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    for (index, ch) in chars.iter().enumerate() {
        if *ch == '`' && chars.iter().skip(index + 1).any(|later| *later == '`') {
            out.push('\\');
        }
        out.push(*ch);
    }
    out
}

fn escape_block_starts(text: &str) -> String {
    text.split('\n')
        .map(escape_block_line)
        .collect::<Vec<_>>()
        .join("\n")
}

fn escape_block_line(line: &str) -> String {
    let chars: Vec<char> = line.chars().collect();
    let Some(index) = block_marker(&chars) else {
        return line.to_owned();
    };
    let mut out = String::with_capacity(line.len() + 1);
    for (position, ch) in chars.iter().enumerate() {
        if position == index {
            out.push('\\');
        }
        out.push(*ch);
    }
    out
}

fn block_marker(chars: &[char]) -> Option<usize> {
    let first = *chars.first()?;
    let rest_is_blank = |index: usize| chars.get(index).is_none_or(|ch| ch.is_whitespace());
    if first == '>' {
        return Some(0);
    }
    if first == '#' {
        let run = chars.iter().take_while(|ch| **ch == '#').count();
        if run <= 6 && rest_is_blank(run) {
            return Some(0);
        }
    }
    if (first == '-' || first == '+') && rest_is_blank(1) {
        return Some(0);
    }
    if chars.starts_with(&['~', '~', '~']) {
        return Some(0);
    }
    if matches!(first, '-' | '=' | ':' | '|' | '~')
        && chars
            .iter()
            .all(|ch| matches!(ch, '-' | '=' | ':' | '|' | '~' | ' ' | '\t'))
    {
        return Some(0);
    }
    let digits = chars.iter().take_while(|ch| ch.is_ascii_digit()).count();
    if (1..=9).contains(&digits)
        && let Some(marker) = chars.get(digits)
        && (*marker == '.' || *marker == ')')
        && rest_is_blank(digits + 1)
    {
        return Some(digits);
    }
    None
}

pub(crate) struct MarkdownDescription {
    sections: Vec<String>,
    last_is_inline: bool,
}

impl MarkdownDescription {
    pub(crate) fn new() -> Self {
        Self {
            sections: Vec::new(),
            last_is_inline: false,
        }
    }

    pub(crate) fn info(&mut self, facts: &[Option<String>]) -> &mut Self {
        let text = facts
            .iter()
            .flatten()
            .filter(|fact| !fact.trim().is_empty())
            .map(|fact| escape_markdown(fact.trim()))
            .collect::<Vec<_>>()
            .join(" · ");
        self.add_inline(&text);
        self
    }

    pub(crate) fn description(&mut self, text: Option<&str>) -> &mut Self {
        let section = text.map(|text| escape_markdown(text.trim()));
        self.add(section);
        self
    }

    #[cfg(test)]
    pub(crate) fn alt_titles(&mut self, titles: &[String]) -> &mut Self {
        let mut seen: Vec<String> = Vec::new();
        let mut escaped: Vec<String> = Vec::new();
        for title in titles {
            let trimmed = title.trim();
            if trimmed.is_empty() || seen.iter().any(|kept| kept == trimmed) {
                continue;
            }
            seen.push(trimmed.to_owned());
            escaped.push(escape_markdown(trimmed));
        }
        self.add(markdown_list("Alternative Names", &escaped));
        self
    }

    #[cfg(test)]
    pub(crate) fn field(&mut self, label: &str, value: Option<&str>) -> &mut Self {
        let Some(value) = value else {
            return self;
        };
        let trimmed = value.trim();
        if trimmed.is_empty() {
            return self;
        }
        self.add_inline(&format!(
            "**{}:** {}",
            escape_markdown(label),
            escape_markdown(trimmed)
        ));
        self
    }

    pub(crate) fn build(&self) -> Option<String> {
        if self.sections.is_empty() {
            return None;
        }
        Some(self.sections.join("\n\n"))
    }

    fn add(&mut self, section: Option<String>) {
        let Some(section) = section else {
            return;
        };
        if section.trim().is_empty() {
            return;
        }
        self.sections.push(section);
        self.last_is_inline = false;
    }

    fn add_inline(&mut self, text: &str) {
        if text.trim().is_empty() {
            return;
        }
        match self.sections.last_mut() {
            Some(last) if self.last_is_inline => {
                last.push_str(" · ");
                last.push_str(text);
            }
            _ => self.sections.push(text.to_owned()),
        }
        self.last_is_inline = true;
    }
}

impl Default for MarkdownDescription {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
fn markdown_list(label: &str, items: &[String]) -> Option<String> {
    let lines: Vec<&String> = items
        .iter()
        .filter(|item| !item.trim().is_empty())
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn info_and_fields_share_a_line() {
        let mut builder = MarkdownDescription::new();
        let description = builder
            .info(&[
                None,
                Some("2021".to_owned()),
                Some("Manga".to_owned()),
                Some(" Serialized ".to_owned()),
            ])
            .field("Chapters", Some("55"))
            .field("Views", Some("8.5K"))
            .build();
        assert_eq!(
            description.as_deref(),
            Some("2021 · Manga · Serialized · **Chapters:** 55 · **Views:** 8.5K")
        );
    }

    #[test]
    fn sections_are_separated_by_a_blank_line() {
        let mut builder = MarkdownDescription::new();
        let description = builder
            .info(&[Some("2021".to_owned())])
            .description(Some("  A summary  "))
            .alt_titles(&["One".to_owned(), " One ".to_owned(), "Two".to_owned()])
            .build();
        assert_eq!(
            description.as_deref(),
            Some("2021\n\nA summary\n\n**Alternative Names:**\n- One\n- Two")
        );
    }

    #[test]
    fn empty_builder_returns_nothing() {
        let mut builder = MarkdownDescription::new();
        assert_eq!(builder.info(&[None, Some("  ".to_owned())]).build(), None);
    }

    #[test]
    fn escaping_marks_markdown_syntax() {
        assert_eq!(escape_markdown("a *b* [c] <d>"), "a \\*b\\* \\[c\\] \\<d>");
        assert_eq!(escape_markdown("- item"), "\\- item");
        assert_eq!(escape_markdown("1. item"), "1\\. item");
        assert_eq!(escape_markdown("# heading"), "\\# heading");
        assert_eq!(escape_markdown("plain `code`"), "plain \\`code`");
        assert_eq!(escape_markdown("only ` one"), "only ` one");
    }
}
