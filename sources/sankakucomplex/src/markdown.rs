use std::sync::LazyLock;

use regex::Regex;

const INLINE_CHARS: &[char] = &['\\', '*', '_', '[', ']', '<'];
const SETEXT_CHARS: &[char] = &['-', '=', ':', '|', '~'];

static DTEXT_LINK: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r#""([^"]+)":(https?://\S+)"#).ok());
static DTEXT_WIKI: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\[\[([^\]]+)]]").ok());

pub(crate) fn escape_markdown(text: &str) -> String {
    let syntax = escape_syntax(text);
    escape_backticks(&syntax)
}

fn escape_syntax(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for (index, line) in text.split('\n').enumerate() {
        if index > 0 {
            out.push('\n');
        }
        let trimmed = line.trim_start_matches([' ', '\t']);
        let mut escaped = String::with_capacity(trimmed.len());
        for ch in trimmed.chars() {
            if INLINE_CHARS.contains(&ch) {
                escaped.push('\\');
            }
            escaped.push(ch);
        }
        out.push_str(&escape_block(&escaped));
    }
    out
}

fn escape_block(line: &str) -> String {
    let Some(first) = line.chars().next() else {
        return String::new();
    };
    let rest = line.chars().nth(1);
    let escape = || format!("\\{line}");
    if first == '>' {
        return escape();
    }
    if first == '#' {
        let hashes = line.chars().take_while(|ch| *ch == '#').take(6).count();
        let next = line.chars().nth(hashes);
        if next.is_none_or(|ch| ch.is_ascii_whitespace()) {
            return escape();
        }
    }
    if matches!(first, '-' | '+') && rest.is_none_or(|ch| ch.is_ascii_whitespace()) {
        return escape();
    }
    if line.starts_with("~~~") {
        return escape();
    }
    if line
        .chars()
        .all(|ch| SETEXT_CHARS.contains(&ch) || ch == ' ' || ch == '\t')
    {
        return escape();
    }
    if let Some(escaped) = escape_ordered_item(line) {
        return escaped;
    }
    line.to_owned()
}

fn escape_ordered_item(line: &str) -> Option<String> {
    let digits = line.chars().take_while(char::is_ascii_digit).count();
    if digits == 0 || digits > 9 {
        return None;
    }
    let marker = line.chars().nth(digits)?;
    if marker != '.' && marker != ')' {
        return None;
    }
    let following = line.chars().nth(digits + 1);
    if following.is_some_and(|ch| !ch.is_ascii_whitespace()) {
        return None;
    }
    Some(format!("{}\\{}", &line[..digits], &line[digits..]))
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

pub(crate) fn dtext_to_markdown(text: &str) -> String {
    let without_wiki = DTEXT_WIKI.as_ref().map_or_else(
        || text.to_owned(),
        |regex| regex.replace_all(text, "$1").into_owned(),
    );
    let Some(regex) = DTEXT_LINK.as_ref() else {
        return without_wiki;
    };
    let mut out = String::with_capacity(without_wiki.len());
    let mut last = 0;
    for captures in regex.captures_iter(&without_wiki) {
        let Some(whole) = captures.get(0) else {
            continue;
        };
        out.push_str(&escape_markdown(&without_wiki[last..whole.start()]));
        if let (Some(label), Some(url)) = (captures.get(1), captures.get(2)) {
            out.push('[');
            out.push_str(&escape_markdown(label.as_str()));
            out.push_str("](");
            out.push_str(url.as_str());
            out.push(')');
        }
        last = whole.end();
    }
    out.push_str(&escape_markdown(&without_wiki[last..]));
    out
}

pub(crate) struct Description {
    sections: Vec<String>,
    last_is_inline: bool,
}

impl Description {
    pub(crate) fn new() -> Self {
        Self {
            sections: Vec::new(),
            last_is_inline: false,
        }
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

    fn add_inline(&mut self, text: Option<String>) {
        let Some(text) = text else {
            return;
        };
        if text.trim().is_empty() {
            return;
        }
        if self.last_is_inline
            && let Some(last) = self.sections.last_mut()
        {
            last.push_str(" · ");
            last.push_str(&text);
            return;
        }
        self.sections.push(text);
        self.last_is_inline = true;
    }

    pub(crate) fn info<'a>(&mut self, facts: impl IntoIterator<Item = Option<&'a str>>) {
        let joined = facts
            .into_iter()
            .flatten()
            .map(str::trim)
            .filter(|fact| !fact.is_empty())
            .map(escape_markdown)
            .collect::<Vec<_>>()
            .join(" · ");
        if !joined.is_empty() {
            self.add_inline(Some(joined));
        }
    }

    pub(crate) fn markdown(&mut self, text: Option<&str>) {
        self.add(text.map(|text| text.trim().to_owned()));
    }

    pub(crate) fn field(&mut self, label: &str, value: Option<&str>) {
        let Some(value) = value.map(str::trim).filter(|value| !value.is_empty()) else {
            return;
        };
        self.add_inline(Some(format!(
            "**{}:** {}",
            escape_markdown(label),
            escape_markdown(value)
        )));
    }

    pub(crate) fn alt_titles(&mut self, titles: &[String]) {
        let mut seen = Vec::new();
        for title in titles {
            let title = title.trim();
            if !title.is_empty() && !seen.contains(&title) {
                seen.push(title);
            }
        }
        if seen.is_empty() {
            return;
        }
        let items = seen
            .iter()
            .map(|title| format!("- {}", escape_markdown(title)))
            .collect::<Vec<_>>()
            .join("\n");
        self.add(Some(format!(
            "**{}:**\n{items}",
            escape_markdown("Alternative Names")
        )));
    }

    pub(crate) fn build(self) -> Option<String> {
        if self.sections.is_empty() {
            return None;
        }
        Some(self.sections.join("\n\n"))
    }
}

#[cfg(test)]
mod tests {
    use super::{Description, dtext_to_markdown, escape_markdown};

    #[test]
    fn escapes_inline_and_block_syntax() {
        assert_eq!(
            escape_markdown("*bold* [link] <tag> a_b"),
            "\\*bold\\* \\[link\\] \\<tag> a\\_b"
        );
        assert_eq!(escape_markdown("# heading"), "\\# heading");
        assert_eq!(escape_markdown("---"), "\\---");
        assert_eq!(escape_markdown("1. first"), "1\\. first");
    }

    #[test]
    fn dtext_wiki_and_link() {
        assert_eq!(
            dtext_to_markdown("see [[tag_name]] here"),
            "see tag\\_name here"
        );
        assert_eq!(
            dtext_to_markdown(r#"read "this":https://example.com/a now"#),
            "read [this](https://example.com/a)now"
        );
    }

    #[test]
    fn description_joins_info_and_fields_on_one_line() {
        let mut description = Description::new();
        description.info([Some("3 books"), Some("English")]);
        description.field("Circle", Some("JMoz"));
        description.field("Characters", Some("  "));
        assert_eq!(
            description.build(),
            Some("3 books · English · **Circle:** JMoz".to_owned())
        );
    }

    #[test]
    fn description_with_nothing_is_none() {
        let mut description = Description::new();
        description.info([None, Some(" ")]);
        description.markdown(Some("   "));
        assert!(description.build().is_none());
    }

    #[test]
    fn alt_titles_are_a_list_without_repeats() {
        let mut description = Description::new();
        description.alt_titles(&["Peach".to_owned(), "Peach".to_owned()]);
        assert_eq!(
            description.build(),
            Some("**Alternative Names:**\n- Peach".to_owned())
        );
    }
}
