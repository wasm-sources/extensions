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

    fn add_inline(&mut self, text: Option<String>) {
        let Some(text) = text.filter(|text| !text.trim().is_empty()) else {
            return;
        };
        if self.last_is_inline {
            if let Some(last) = self.sections.last_mut() {
                last.push_str(" · ");
                last.push_str(&text);
            }
        } else {
            self.sections.push(text);
        }
        self.last_is_inline = true;
    }

    pub(crate) fn info(&mut self, facts: &[String]) {
        let joined: Vec<String> = facts
            .iter()
            .filter(|fact| !fact.trim().is_empty())
            .map(|fact| escape_markdown(fact.trim()))
            .collect();
        if !joined.is_empty() {
            self.add_inline(Some(joined.join(" · ")));
        }
    }

    pub(crate) fn field(&mut self, label: &str, values: &[String]) {
        let joined: Vec<&str> = values
            .iter()
            .filter(|value| !value.trim().is_empty())
            .map(|value| value.trim())
            .collect();
        if joined.is_empty() {
            return;
        }
        self.add_inline(Some(format!(
            "**{}:** {}",
            escape_markdown(label),
            escape_markdown(&joined.join(", "))
        )));
    }

    pub(crate) fn build(&self) -> Option<String> {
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

pub(crate) fn escape_markdown(text: &str) -> String {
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
    escape_backticks(&out)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn info_and_field_share_a_line() {
        let mut builder = Builder::new();
        builder.info(&["24ページ".to_owned()]);
        builder.field("原作", &["オリジナル".to_owned()]);
        builder.field("キャラ", &[String::new()]);
        assert_eq!(
            builder.build().as_deref(),
            Some("24ページ · **原作:** オリジナル")
        );
    }

    #[test]
    fn fields_join_values_with_commas() {
        let mut builder = Builder::new();
        builder.field("内容", &["a".to_owned(), " b ".to_owned(), String::new()]);
        assert_eq!(builder.build().as_deref(), Some("**内容:** a, b"));
    }

    #[test]
    fn empty_builder_has_no_description() {
        assert_eq!(Builder::new().build(), None);
    }
}
