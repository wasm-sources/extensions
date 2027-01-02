pub(crate) fn escape_markdown(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        if matches!(
            ch,
            '\\' | '*' | '_' | '~' | '[' | ']' | '#' | '>' | '<' | '|'
        ) {
            out.push('\\');
        }
        out.push(ch);
    }
    escape_backticks(&out)
}

fn escape_backticks(input: &str) -> String {
    let Some(last) = input.rfind('`') else {
        return input.to_owned();
    };
    let mut out = String::with_capacity(input.len() + 4);
    for (idx, ch) in input.char_indices() {
        if ch == '`' && idx < last {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

#[derive(Default)]
pub(crate) struct MarkdownDescription {
    sections: Vec<String>,
    last_is_inline: bool,
}

impl MarkdownDescription {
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

    pub(crate) fn info(&mut self, facts: &[Option<&str>]) {
        let joined: Vec<String> = facts
            .iter()
            .filter_map(|fact| fact.map(str::trim).filter(|s| !s.is_empty()))
            .map(escape_markdown)
            .collect();
        if !joined.is_empty() {
            self.add_inline(Some(joined.join(" · ")));
        }
    }

    pub(crate) fn description(&mut self, text: Option<&str>) {
        self.add(text.map(|s| escape_markdown(s.trim())));
    }

    pub(crate) fn build(self) -> Option<String> {
        if self.sections.is_empty() {
            None
        } else {
            Some(self.sections.join("\n\n"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escape_markdown_handles_inline_and_backticks() {
        assert_eq!(escape_markdown("a *b* `c` `d`"), "a \\*b\\* \\`c\\` \\`d`");
    }
}
