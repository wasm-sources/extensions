use chrono::DateTime;

const SEPARATOR: &str = "---";
const BLOCK_CHARS: &[char] = &['-', '=', ':', '|', '~', ' ', '\t'];

#[must_use]
pub(crate) fn escape_markdown(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for (index, line) in input.split('\n').enumerate() {
        if index > 0 {
            out.push('\n');
        }
        let trimmed = line.trim_start_matches([' ', '\t']);
        let inline = escape_inline(trimmed);
        out.push_str(&escape_block_start(&inline));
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

fn escape_block_start(line: &str) -> String {
    let mut chars = line.chars();
    let Some(first) = chars.next() else {
        return String::new();
    };
    let rest: &str = chars.as_str();
    let starts_blank = |text: &str| text.is_empty() || text.starts_with(char::is_whitespace);

    if first == '>' || line.starts_with("~~~") {
        return format!("\\{line}");
    }
    if first == '#' {
        let hashes = line.chars().take_while(|ch| *ch == '#').count();
        if (1..=6).contains(&hashes) && starts_blank(&line[hashes..]) {
            return format!("\\{line}");
        }
    }
    if (first == '-' || first == '+') && starts_blank(rest) {
        return format!("\\{line}");
    }
    if matches!(first, '-' | '=' | ':' | '|' | '~')
        && line.chars().all(|ch| BLOCK_CHARS.contains(&ch))
    {
        return format!("\\{line}");
    }
    if let Some(escaped) = escape_ordered_marker(line) {
        return escaped;
    }
    line.to_owned()
}

fn escape_ordered_marker(line: &str) -> Option<String> {
    let digits = line.chars().take_while(char::is_ascii_digit).count();
    if !(1..=9).contains(&digits) {
        return None;
    }
    let marker = line[digits..].chars().next()?;
    if marker != '.' && marker != ')' {
        return None;
    }
    let after = &line[digits + marker.len_utf8()..];
    if !(after.is_empty() || after.starts_with(char::is_whitespace)) {
        return None;
    }
    Some(format!("{}\\{}", &line[..digits], &line[digits..]))
}

fn escape_backticks(input: &str) -> String {
    let chars: Vec<char> = input.chars().collect();
    let mut out = String::with_capacity(input.len());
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

#[derive(Default)]
pub(crate) struct MarkdownDescription {
    sections: Vec<String>,
}

impl MarkdownDescription {
    fn add(&mut self, section: Option<String>) {
        let Some(section) = section.filter(|section| !section.trim().is_empty()) else {
            return;
        };
        self.sections.push(section);
    }

    pub(crate) fn description(&mut self, text: Option<&str>) {
        self.add(text.map(|text| escape_markdown(text.trim())));
    }

    #[must_use]
    pub(crate) fn build(self) -> Option<String> {
        let mut kept: Vec<String> = Vec::new();
        for section in self.sections {
            if section != SEPARATOR
                || (!kept.is_empty() && kept.last().is_some_and(|last| last != SEPARATOR))
            {
                kept.push(section);
            }
        }
        if kept.last().is_some_and(|last| last == SEPARATOR) {
            kept.pop();
        }
        let joined = kept.join("\n\n");
        (!joined.is_empty()).then_some(joined)
    }
}

#[must_use]
pub(crate) fn parse_instant(raw: Option<&str>) -> i64 {
    raw.and_then(|raw| DateTime::parse_from_rfc3339(raw).ok())
        .map_or(0, |datetime| datetime.timestamp_millis())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_and_inline_markers_are_escaped() {
        assert_eq!(escape_markdown("# Title"), "\\# Title");
        assert_eq!(escape_markdown("1. item"), "1\\. item");
        assert_eq!(escape_markdown("a_b *c*"), "a\\_b \\*c\\*");
        assert_eq!(escape_markdown("  plain"), "plain");
        assert_eq!(escape_markdown("---"), "\\---");
    }

    #[test]
    fn instants_parse_only_as_full_iso_strings() {
        assert_eq!(
            parse_instant(Some("2026-05-24T13:06:12.516952+00:00")),
            1_779_627_972_516
        );
        assert_eq!(parse_instant(Some("2026-05-24")), 0);
        assert_eq!(parse_instant(None), 0);
    }
}
