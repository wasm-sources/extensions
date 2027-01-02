use ext_common::markdown::escape_markdown;

#[derive(Clone, Copy, Default)]
enum Tail {
    #[default]
    Block,
    Inline,
}

#[derive(Default)]
pub(crate) struct Description {
    sections: Vec<String>,
    tail: Tail,
}

impl Description {
    fn add(&mut self, section: Option<String>) {
        if let Some(section) = section.filter(|section| !section.trim().is_empty()) {
            self.sections.push(section);
            self.tail = Tail::Block;
        }
    }

    fn add_inline(&mut self, text: Option<String>) {
        let Some(text) = text.filter(|text| !text.trim().is_empty()) else {
            return;
        };
        let joiner = match self.tail {
            Tail::Block => None,
            Tail::Inline => Some(" · "),
        };
        match (joiner, self.sections.last_mut()) {
            (Some(joiner), Some(last)) => {
                last.push_str(joiner);
                last.push_str(&text);
            }
            _ => self.sections.push(text),
        }
        self.tail = Tail::Inline;
    }

    pub(crate) fn info(&mut self, facts: &[Option<String>]) {
        let text: Vec<String> = facts
            .iter()
            .flatten()
            .filter(|fact| !fact.trim().is_empty())
            .map(|fact| escape_markdown(fact.trim()))
            .collect();
        self.add_inline(Some(text.join(" · ")));
    }

    pub(crate) fn description(&mut self, text: Option<&str>) {
        self.add(text.map(|text| escape_markdown(text.trim())));
    }

    #[must_use]
    pub(crate) fn build(self) -> Option<String> {
        let text = self.sections.join("\n\n");
        (!text.is_empty()).then_some(text)
    }
}

pub(crate) fn distinct(items: Vec<String>) -> Vec<String> {
    let mut unique: Vec<String> = Vec::with_capacity(items.len());
    for item in items {
        if !unique.contains(&item) {
            unique.push(item);
        }
    }
    unique
}
