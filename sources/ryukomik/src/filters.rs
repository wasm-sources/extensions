use ext_common::api::{Filter, FilterChange};

pub(crate) const TYPE_OPTIONS: [(&str, &str); 4] = [
    ("Semua", ""),
    ("Manga", "manga"),
    ("Manhwa", "manhwa"),
    ("Manhua", "manhua"),
];

pub(crate) const STATUS_OPTIONS: [(&str, &str); 3] = [
    ("Semua", ""),
    ("Ongoing (Berjalan)", "ongoing"),
    ("Completed (Tamat)", "end"),
];

pub(crate) const ORDER_OPTIONS: [(&str, &str); 4] = [
    ("Default", ""),
    ("Chapter Terbaru", "modified"),
    ("Komik Terbaru", "date"),
    ("Acak", "rand"),
];

pub(crate) const LETTER_OPTIONS: [(&str, &str); 28] = [
    ("Semua", ""),
    ("#", "%23"),
    ("A", "A"),
    ("B", "B"),
    ("C", "C"),
    ("D", "D"),
    ("E", "E"),
    ("F", "F"),
    ("G", "G"),
    ("H", "H"),
    ("I", "I"),
    ("J", "J"),
    ("K", "K"),
    ("L", "L"),
    ("M", "M"),
    ("N", "N"),
    ("O", "O"),
    ("P", "P"),
    ("Q", "Q"),
    ("R", "R"),
    ("S", "S"),
    ("T", "T"),
    ("U", "U"),
    ("V", "V"),
    ("W", "W"),
    ("X", "X"),
    ("Y", "Y"),
    ("Z", "Z"),
];

pub(crate) const GENRE_OPTIONS: [(&str, &str); 39] = [
    ("Semua", ""),
    ("Action", "action"),
    ("Adventure", "adventure"),
    ("Boys' Love", "boys'-love"),
    ("Comedy", "comedy"),
    ("Crime", "crime"),
    ("Drama", "drama"),
    ("Ecchi", "ecchi"),
    ("Fantasy", "fantasy"),
    ("Girls' Love", "girls'-love"),
    ("Harem", "harem"),
    ("Historical", "historical"),
    ("Horror", "horror"),
    ("Isekai", "isekai"),
    ("Josei", "josei"),
    ("Magical Girls", "magical-girls"),
    ("Martial Arts", "martial-arts"),
    ("Mecha", "mecha"),
    ("Medical", "medical"),
    ("Music", "music"),
    ("Mystery", "mystery"),
    ("Philosophical", "philosophical"),
    ("Psychological", "psychological"),
    ("Romance", "romance"),
    ("School Life", "school-life"),
    ("Sci-Fi", "sci-fi"),
    ("Seinen", "seinen"),
    ("Shoujo", "shoujo"),
    ("Shoujo Ai", "shoujo-ai"),
    ("Shounen", "shounen"),
    ("Shounen Ai", "shounen-ai"),
    ("Slice of Life", "slice-of-life"),
    ("Sports", "sports"),
    ("Superhero", "superhero"),
    ("Supernatural", "supernatural"),
    ("Thriller", "thriller"),
    ("Tragedy", "tragedy"),
    ("Wuxia", "wuxia"),
    ("Yuri", "yuri"),
];

pub(crate) const TYPE_POSITION: i32 = 0;
pub(crate) const STATUS_POSITION: i32 = 1;
pub(crate) const ORDER_POSITION: i32 = 2;
pub(crate) const LETTER_POSITION: i32 = 3;
pub(crate) const GENRE_POSITION: i32 = 5;

#[must_use]
pub(crate) fn filters() -> Vec<Filter> {
    vec![
        select("Tipe Komik", &TYPE_OPTIONS),
        select("Status", &STATUS_OPTIONS),
        select("Urutkan Berdasarkan", &ORDER_OPTIONS),
        select("Huruf Awalan", &LETTER_OPTIONS),
        Filter::Separator {
            name: String::new(),
        },
        select("Genre", &GENRE_OPTIONS),
    ]
}

fn select(name: &str, options: &[(&str, &str)]) -> Filter {
    Filter::Select {
        name: name.to_owned(),
        values: options
            .iter()
            .map(|(label, _)| (*label).to_owned())
            .collect(),
        default: 0,
    }
}

#[must_use]
pub(crate) fn selected(
    changes: &[FilterChange],
    position: i32,
    options: &[(&str, &str)],
) -> String {
    let state = changes
        .iter()
        .rev()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .filter(|state| *state < options.len())
        .unwrap_or(0);
    options
        .get(state)
        .map_or_else(String::new, |(_, value)| (*value).to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn change(position: i32, state: i32) -> FilterChange {
        FilterChange {
            position,
            select_state: Some(state),
            ..FilterChange::default()
        }
    }

    #[test]
    fn the_filter_list_matches_the_kotlin_order() {
        let filters = filters();
        let names: Vec<String> = filters
            .iter()
            .filter_map(|filter| match filter {
                Filter::Select { name, .. } | Filter::Separator { name } => Some(name.clone()),
                Filter::Header { .. }
                | Filter::Text { .. }
                | Filter::CheckBox { .. }
                | Filter::TriState { .. }
                | Filter::Sort { .. }
                | Filter::Group { .. } => None,
            })
            .collect();
        assert_eq!(
            names,
            vec![
                "Tipe Komik",
                "Status",
                "Urutkan Berdasarkan",
                "Huruf Awalan",
                "",
                "Genre"
            ]
        );
    }

    #[test]
    fn selections_map_to_their_option_values() {
        assert_eq!(selected(&[], TYPE_POSITION, &TYPE_OPTIONS), "");
        assert_eq!(
            selected(&[change(0, 2)], TYPE_POSITION, &TYPE_OPTIONS),
            "manhwa"
        );
        assert_eq!(
            selected(&[change(1, 2)], STATUS_POSITION, &STATUS_OPTIONS),
            "end"
        );
        assert_eq!(
            selected(&[change(2, 1)], ORDER_POSITION, &ORDER_OPTIONS),
            "modified"
        );
        assert_eq!(
            selected(&[change(3, 1)], LETTER_POSITION, &LETTER_OPTIONS),
            "%23"
        );
        assert_eq!(
            selected(&[change(5, 23)], GENRE_POSITION, &GENRE_OPTIONS),
            "romance"
        );
    }
}
