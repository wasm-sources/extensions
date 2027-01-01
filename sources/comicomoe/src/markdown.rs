use ext_common::markdown::escape_markdown;

#[derive(Clone, Copy, Default)]
enum Tail {
    #[default]
    Block,
    Inline,
    Rating,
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
            Tail::Rating => Some("\n"),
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

    pub(crate) fn rating(&mut self, value: Option<f64>, votes: Option<i64>) {
        let Some(value) = value.filter(|value| value.is_finite()) else {
            return;
        };
        let votes = votes.map_or_default(|count| format!(" ({count})"));
        self.add(Some(format!(
            "{} {}{votes}",
            rating_stars(value, 10.0),
            format_number(value)
        )));
        self.tail = Tail::Rating;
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

    pub(crate) fn alt_titles(&mut self, titles: &[String]) {
        let items: Vec<String> = distinct(
            titles
                .iter()
                .map(|title| title.trim().to_owned())
                .filter(|title| !title.is_empty())
                .collect(),
        )
        .iter()
        .map(|title| escape_markdown(title))
        .collect();
        self.add(markdown_list("Alternative Names", &items));
    }

    pub(crate) fn links(&mut self, links: &[(String, String)]) {
        let items: Vec<String> = links
            .iter()
            .filter(|(_, url)| !url.trim().is_empty())
            .map(|(text, url)| format!("[{}]({})", escape_markdown(text), encode_markdown_url(url)))
            .collect();
        self.add(markdown_list("Links", &items));
    }

    #[must_use]
    pub(crate) fn build(self) -> Option<String> {
        let text = self.sections.join("\n\n");
        (!text.is_empty()).then_some(text)
    }
}

fn markdown_list(label: &str, items: &[String]) -> Option<String> {
    let lines: Vec<String> = items
        .iter()
        .filter(|item| !item.trim().is_empty())
        .map(|item| format!("- {item}"))
        .collect();
    if lines.is_empty() {
        return None;
    }
    Some(format!(
        "**{}:**\n{}",
        escape_markdown(label),
        lines.join("\n")
    ))
}

#[expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "the value is clamped to 0..=10 before the cast"
)]
fn rating_stars(rating: f64, max: f64) -> String {
    let halves = (rating * 10.0 / max - 0.5).ceil().clamp(0.0, 10.0) as usize;
    format!(
        "{}{}{}",
        "★".repeat(halves / 2),
        "✬".repeat(halves % 2),
        "☆".repeat(5 - halves.div_ceil(2))
    )
}

fn format_number(value: f64) -> String {
    let rounded = (value * 100.0).round() / 100.0;
    let text = format!("{rounded:.2}");
    text.trim_end_matches('0').trim_end_matches('.').to_owned()
}

fn encode_markdown_url(url: &str) -> String {
    url.replace(' ', "%20")
        .replace('(', "%28")
        .replace(')', "%29")
        .replace('`', "%60")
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rating_line_has_stars_number_and_votes() {
        let mut description = Description::default();
        description.rating(Some(8.24), Some(378));
        description.info(&[Some("2017".to_owned()), Some("Suggestive".to_owned())]);
        assert_eq!(
            description.build().as_deref(),
            Some("★★★★☆ 8.24 (378)\n2017 · Suggestive")
        );
    }

    #[test]
    fn rating_stars_use_half_steps() {
        assert_eq!(rating_stars(10.0, 10.0), "★★★★★");
        assert_eq!(rating_stars(5.0, 10.0), "★★✬☆☆");
        assert_eq!(rating_stars(0.0, 10.0), "☆☆☆☆☆");
    }

    #[test]
    fn numbers_drop_trailing_zeros() {
        assert_eq!(format_number(8.5), "8.5");
        assert_eq!(format_number(9.0), "9");
        assert_eq!(format_number(8.24), "8.24");
    }

    #[test]
    fn empty_sections_build_nothing() {
        let mut description = Description::default();
        description.description(Some("   "));
        description.alt_titles(&[" ".to_owned()]);
        assert_eq!(description.build(), None);
    }
}
