use ext_common::markdown::{escape_markdown, html_to_markdown};

const SEPARATOR: &str = " · ";

#[derive(Default)]
pub(crate) struct Description {
    sections: Vec<String>,
    last_is_inline: bool,
}

impl Description {
    fn add(&mut self, section: Option<String>) {
        let Some(section) = section.filter(|section| !section.trim().is_empty()) else {
            return;
        };
        self.sections.push(section);
        self.last_is_inline = false;
    }

    fn add_inline(&mut self, text: Option<String>) {
        let Some(text) = text.filter(|text| !text.trim().is_empty()) else {
            return;
        };
        if self.last_is_inline {
            if let Some(last) = self.sections.last_mut() {
                last.push_str(SEPARATOR);
                last.push_str(&text);
            }
        } else {
            self.sections.push(text);
        }
        self.last_is_inline = true;
    }

    pub(crate) fn info(&mut self, facts: &[Option<&str>]) {
        let text = facts
            .iter()
            .flatten()
            .map(|fact| fact.trim())
            .filter(|fact| !fact.is_empty())
            .map(escape_markdown)
            .collect::<Vec<_>>()
            .join(SEPARATOR);
        self.add_inline(Some(text));
    }

    pub(crate) fn description_html(&mut self, html: &str, base_url: &str) {
        self.add(Some(html_to_markdown(html, base_url, false)));
    }

    #[must_use]
    pub(crate) fn build(self) -> Option<String> {
        (!self.sections.is_empty()).then(|| self.sections.join("\n\n"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inline_facts_join_with_dots() {
        let mut description = Description::default();
        description.info(&[Some("Manhwa"), None, Some("")]);
        assert_eq!(description.build().as_deref(), Some("Manhwa"));
    }
}
