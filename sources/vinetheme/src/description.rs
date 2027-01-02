const SEPARATOR: &str = "---";

#[derive(Default)]
pub(crate) struct Markdown {
    sections: Vec<String>,
    last_is_inline: bool,
}

impl Markdown {
    fn add(&mut self, section: String) {
        if section.trim().is_empty() {
            return;
        }
        self.sections.push(section);
        self.last_is_inline = false;
    }

    fn add_inline(&mut self, text: String) {
        if text.trim().is_empty() {
            return;
        }
        if self.last_is_inline
            && let Some(last) = self.sections.last_mut()
        {
            last.push_str(" · ");
            last.push_str(&text);
        } else {
            self.sections.push(text);
        }
        self.last_is_inline = true;
    }

    pub(crate) fn info(&mut self, text: &str) {
        self.add_inline(escape(text.trim()));
    }

    pub(crate) fn separator(&mut self) {
        self.add(SEPARATOR.to_owned());
    }

    pub(crate) fn description_raw(&mut self, text: &str) {
        self.add(text.trim().to_owned());
    }

    #[must_use]
    pub(crate) fn build(self) -> Option<String> {
        let mut kept: Vec<String> = Vec::with_capacity(self.sections.len());
        for section in self.sections {
            if section == SEPARATOR && kept.last().is_none_or(|last| last == SEPARATOR) {
                continue;
            }
            kept.push(section);
        }
        if kept.last().is_some_and(|last| last == SEPARATOR) {
            kept.pop();
        }
        if kept.is_empty() {
            None
        } else {
            Some(kept.join("\n\n"))
        }
    }
}

fn is_space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\r' | '\n')
}

fn starts_block(line: &str) -> bool {
    if line.starts_with('>') || line.starts_with("~~~") {
        return true;
    }
    let hashes = line.bytes().take_while(|byte| *byte == b'#').count();
    if (1..=6).contains(&hashes) && line[hashes..].chars().next().is_none_or(is_space) {
        return true;
    }
    let mut chars = line.chars();
    if matches!(chars.next(), Some('-' | '+')) && chars.next().is_none_or(is_space) {
        return true;
    }
    line.chars()
        .next()
        .is_some_and(|c| matches!(c, '-' | '=' | ':' | '|' | '~'))
        && line
            .chars()
            .all(|c| matches!(c, '-' | '=' | ':' | '|' | '~' | ' ' | '\t'))
}

fn escape_ordered(line: &str) -> String {
    let digits = line.bytes().take_while(u8::is_ascii_digit).count();
    let delimiter = line[digits..].chars().next();
    if (1..=9).contains(&digits)
        && matches!(delimiter, Some('.' | ')'))
        && line[digits + 1..].chars().next().is_none_or(is_space)
    {
        return format!("{}\\{}", &line[..digits], &line[digits..]);
    }
    line.to_owned()
}

fn escape_line(line: &str) -> String {
    let inline: String = line
        .trim_start_matches([' ', '\t'])
        .chars()
        .flat_map(|c| {
            if matches!(c, '\\' | '*' | '_' | '[' | ']' | '<') {
                vec!['\\', c]
            } else {
                vec![c]
            }
        })
        .collect();
    let block = if starts_block(&inline) {
        format!("\\{inline}")
    } else {
        inline
    };
    escape_ordered(&block)
}

fn escape_backticks(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for (index, c) in input.char_indices() {
        if c == '`' && input[index + 1..].contains('`') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

#[must_use]
pub(crate) fn escape(input: &str) -> String {
    let lines: Vec<String> = input.split('\n').map(escape_line).collect();
    escape_backticks(&lines.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn separators_only_survive_between_content() {
        let mut md = Markdown::default();
        md.separator();
        md.info("Featured");
        md.info("Mature");
        md.separator();
        md.separator();
        assert_eq!(md.build().as_deref(), Some("Featured · Mature"));
    }

    #[test]
    fn escapes_markdown_syntax_only() {
        assert_eq!(escape("a*b_c"), "a\\*b\\_c");
        assert_eq!(escape("- item"), "\\- item");
        assert_eq!(escape("1. one"), "1\\. one");
        assert_eq!(escape("plain text"), "plain text");
    }
}
