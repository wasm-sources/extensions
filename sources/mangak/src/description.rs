#[derive(Default)]
pub(crate) struct Description {
    sections: Vec<String>,
}

impl Description {
    pub(crate) fn markdown(&mut self, markdown: Option<&str>) {
        if let Some(section) = markdown.map(str::trim).filter(|s| !s.is_empty()) {
            self.sections.push(section.to_owned());
        }
    }

    pub(crate) fn build(mut self) -> Option<String> {
        self.sections.retain(|section| !section.trim().is_empty());
        (!self.sections.is_empty()).then(|| self.sections.join("\n\n"))
    }
}
