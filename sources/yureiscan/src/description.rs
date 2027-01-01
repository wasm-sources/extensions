use ext_common::markdown::{escape_markdown, html_to_markdown};

const SEPARATOR: &str = " · ";

#[derive(Default)]
pub(crate) struct Description {
    sections: Vec<String>,
    last_is_inline: bool,
    last_is_rating: bool,
}

impl Description {
    fn add(&mut self, section: Option<String>) {
        let Some(section) = section.filter(|section| !section.trim().is_empty()) else {
            return;
        };
        self.sections.push(section);
        self.last_is_inline = false;
        self.last_is_rating = false;
    }

    fn add_inline(&mut self, text: Option<String>) {
        let Some(text) = text.filter(|text| !text.trim().is_empty()) else {
            return;
        };
        if self.last_is_rating {
            if let Some(last) = self.sections.last_mut() {
                last.push('\n');
                last.push_str(&text);
            }
        } else if self.last_is_inline {
            if let Some(last) = self.sections.last_mut() {
                last.push_str(SEPARATOR);
                last.push_str(&text);
            }
        } else {
            self.sections.push(text);
        }
        self.last_is_inline = true;
        self.last_is_rating = false;
    }

    pub(crate) fn rating(&mut self, rating: Option<f64>, max: u32, votes: Option<i32>) {
        let Some(value) = rating.filter(|value| value.is_finite()) else {
            return;
        };
        let votes = votes.map_or_else(String::new, |count| format!(" ({count})"));
        self.add(Some(format!(
            "{} {}{votes}",
            rating_stars(value, max),
            rating_number(value)
        )));
        self.last_is_rating = true;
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

fn rating_number(rating: f64) -> String {
    let fixed = format!("{rating:.2}");
    let trimmed = fixed.trim_end_matches('0').trim_end_matches('.');
    trimmed.to_owned()
}

#[expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "the value is clamped to 0..=10 before the cast"
)]
fn rating_stars(rating: f64, max: u32) -> String {
    let halves = (rating * 10.0 / f64::from(max) - 0.5)
        .ceil()
        .clamp(0.0, 10.0) as usize;
    let full = "★".repeat(halves / 2);
    let half = "✬".repeat(halves % 2);
    let empty = "☆".repeat(5_usize.saturating_sub(halves.div_ceil(2)));
    format!("{full}{half}{empty}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rating_stars_count_halves() {
        assert_eq!(rating_stars(4.5, 5), "★★★★✬");
        assert_eq!(rating_stars(0.0, 5), "☆☆☆☆☆");
    }

    #[test]
    fn rating_numbers_drop_trailing_zeros() {
        assert_eq!(rating_number(4.0), "4");
        assert_eq!(rating_number(4.5), "4.5");
    }

    #[test]
    fn inline_facts_join_with_dots_and_follow_the_rating_on_a_new_line() {
        let mut description = Description::default();
        description.rating(Some(4.5), 5, Some(12));
        description.info(&[Some("Manhwa"), None, Some("")]);
        assert_eq!(
            description.build().as_deref(),
            Some("★★★★✬ 4.5 (12)\nManhwa")
        );
    }
}
