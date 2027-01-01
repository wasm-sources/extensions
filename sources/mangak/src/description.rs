use ext_common::markdown::escape_markdown;

const SEPARATOR: &str = "---";

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Last {
    #[default]
    Block,
    Inline,
    Rating,
}

#[derive(Default)]
pub(crate) struct Description {
    sections: Vec<String>,
    last: Last,
}

impl Description {
    fn add(&mut self, section: Option<String>) {
        let Some(section) = non_blank(section) else {
            return;
        };
        self.sections.push(section);
        self.last = Last::Block;
    }

    fn add_inline(&mut self, text: Option<String>) {
        let Some(text) = non_blank(text) else {
            return;
        };
        match self.last {
            Last::Rating => {
                if let Some(last) = self.sections.last_mut() {
                    last.push('\n');
                    last.push_str(&text);
                }
            }
            Last::Inline => {
                if let Some(last) = self.sections.last_mut() {
                    last.push_str(" · ");
                    last.push_str(&text);
                }
            }
            Last::Block => self.sections.push(text),
        }
        self.last = Last::Inline;
    }

    pub(crate) fn rating(&mut self, rating: Option<f64>, max: u32, votes: Option<i64>) {
        let Some(value) = rating.filter(|value| value.is_finite()) else {
            return;
        };
        let votes = votes.map_or_default(|count| format!(" ({count})"));
        self.add(Some(format!(
            "{} {}{votes}",
            rating_stars(value, max),
            format_number(value)
        )));
        self.last = Last::Rating;
    }

    pub(crate) fn info(&mut self, facts: &[Option<String>]) {
        let text = facts
            .iter()
            .flatten()
            .map(|fact| fact.trim())
            .filter(|fact| !fact.is_empty())
            .map(escape_markdown)
            .collect::<Vec<_>>()
            .join(" · ");
        self.add_inline(Some(text));
    }

    pub(crate) fn markdown(&mut self, markdown: Option<&str>) {
        self.add(markdown.map(|text| text.trim().to_owned()));
    }

    pub(crate) fn alt_titles(&mut self, titles: &[String], label: &str) {
        let mut seen = Vec::new();
        let items = titles
            .iter()
            .map(|title| title.trim())
            .filter(|title| !title.is_empty())
            .filter(|title| {
                let fresh = !seen.contains(title);
                seen.push(*title);
                fresh
            })
            .map(escape_markdown)
            .collect();
        self.add(markdown_list(label, items));
    }

    pub(crate) fn links(&mut self, links: &[(String, String)], label: &str) {
        let items = links
            .iter()
            .filter(|(_, url)| !url.trim().is_empty())
            .map(|(text, url)| format!("[{}]({})", escape_markdown(text), encode_url(url)))
            .collect();
        self.add(markdown_list(label, items));
    }

    pub(crate) fn build(mut self) -> Option<String> {
        let mut kept: Vec<String> = Vec::with_capacity(self.sections.len());
        for section in std::mem::take(&mut self.sections) {
            if section != SEPARATOR || kept.last().is_some_and(|last| last != SEPARATOR) {
                kept.push(section);
            }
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

fn non_blank(text: Option<String>) -> Option<String> {
    text.filter(|text| !text.trim().is_empty())
}

fn markdown_list(label: &str, items: Vec<String>) -> Option<String> {
    let lines: Vec<String> = items
        .into_iter()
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

fn encode_url(url: &str) -> String {
    url.replace(' ', "%20")
        .replace('(', "%28")
        .replace(')', "%29")
        .replace('`', "%60")
}

fn format_number(value: f64) -> String {
    let text = format!("{value:.2}");
    text.trim_end_matches('0').trim_end_matches('.').to_owned()
}

fn rating_stars(rating: f64, max: u32) -> String {
    let steps = (rating * 10.0 / f64::from(max) - 0.5).ceil();
    let halves = (0..=10).filter(|half| f64::from(*half) < steps).count();
    let full = halves / 2;
    let empty = 5 - halves.div_ceil(2);
    format!(
        "{}{}{}",
        "★".repeat(full),
        "✬".repeat(halves % 2),
        "☆".repeat(empty)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rating_line_shows_stars_number_and_votes() {
        let mut description = Description::default();
        description.rating(Some(5.0), 5, Some(5));
        description.info(&[Some("2025".to_owned()), Some("Pornographic".to_owned())]);
        assert_eq!(
            description.build().as_deref(),
            Some("★★★★★ 5 (5)\n2025 · Pornographic")
        );
    }

    #[test]
    fn half_stars_and_trailing_zeros() {
        assert_eq!(rating_stars(3.5, 5), "★★★✬☆");
        assert_eq!(format_number(4.333), "4.33");
        assert_eq!(format_number(4.0), "4");
    }

    #[test]
    fn separators_next_to_each_other_or_at_the_ends_are_dropped() {
        let mut description = Description::default();
        description.markdown(Some("---"));
        description.markdown(Some("text"));
        description.markdown(Some("---"));
        description.markdown(Some("---"));
        assert_eq!(description.build().as_deref(), Some("text"));
    }
}
