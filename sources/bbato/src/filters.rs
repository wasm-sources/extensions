use ext_common::api::{Filter, FilterChange};

pub(crate) const TYPES: &[(&str, &str)] = &[
    ("Manga", "manga"),
    ("One Shot", "one-shot"),
    ("Doujinshi", "doujinshi"),
    ("Novel", "novel"),
    ("Manhwa", "manhwa"),
    ("Manhua", "manhua"),
];

pub(crate) const GENRES: &[(&str, &str)] = &[
    ("Action", "action"),
    ("Adventure", "adventure"),
    ("Avant Garde", "avant-garde"),
    ("Boys Love", "boys-love"),
    ("Comedy", "comedy"),
    ("Demons", "demons"),
    ("Drama", "drama"),
    ("Ecchi", "ecchi"),
    ("Fantasy", "fantasy"),
    ("Girls Love", "girls-love"),
    ("Gourmet", "gourmet"),
    ("Harem", "harem"),
    ("Horror", "horror"),
    ("Isekai", "isekai"),
    ("Iyashikei", "iyashikei"),
    ("Josei", "josei"),
    ("Kids", "kids"),
    ("Magic", "magic"),
    ("Mahou Shoujo", "mahou-shoujo"),
    ("Martial Arts", "martial-arts"),
    ("Mecha", "mecha"),
    ("Military", "military"),
    ("Music", "music"),
    ("Mystery", "mystery"),
    ("Parody", "parody"),
    ("Psychological", "psychological"),
    ("Reverse Harem", "reverse-harem"),
    ("Romance", "romance"),
    ("School", "school"),
    ("Sci-Fi", "sci-fi"),
    ("Seinen", "seinen"),
    ("Shoujo", "shoujo"),
    ("Shounen", "shounen"),
    ("Slice of Life", "slice-of-life"),
    ("Space", "space"),
    ("Sports", "sports"),
    ("Super Power", "super-power"),
    ("Supernatural", "supernatural"),
    ("Suspense", "suspense"),
    ("Thriller", "thriller"),
    ("Vampire", "vampire"),
];

pub(crate) const STATUSES: &[(&str, &str)] = &[
    ("Completed", "completed"),
    ("Releasing", "releasing"),
    ("On Hiatus", "on_hiatus"),
    ("Discontinued", "discontinued"),
    ("Not Yet Published", "info"),
];

const DECADES: &[(&str, &str)] = &[
    ("2000s", "2000s"),
    ("1990s", "1990s"),
    ("1980s", "1980s"),
    ("1970s", "1970s"),
    ("1960s", "1960s"),
    ("1950s", "1950s"),
    ("1940s", "1940s"),
    ("1930s", "1930s"),
];

pub(crate) const MIN_CHAPTER_NAMES: &[&str] = &[
    "Any",
    ">= 1 chapters",
    ">= 3 chapters",
    ">= 5 chapters",
    ">= 10 chapters",
    ">= 20 chapters",
    ">= 30 chapters",
    ">= 50 chapters",
];
pub(crate) const MIN_CHAPTER_VALUES: &[&str] = &["", "1", "3", "5", "10", "20", "30", "50"];

pub(crate) const SORT_NAMES: &[&str] = &[
    "Recently updated",
    "Recently added",
    "Release date",
    "Name A-Z",
];
pub(crate) const SORT_VALUES: &[&str; 4] = &[
    "recently_updated",
    "recently_added",
    "release_date",
    "title_az",
];

fn checkbox_group(name: &str, values: &[(&str, &str)]) -> Filter {
    Filter::Group {
        name: name.to_owned(),
        filters: values
            .iter()
            .map(|(label, _)| Filter::CheckBox {
                name: (*label).to_owned(),
                default: false,
            })
            .collect(),
    }
}

fn select(name: &str, values: &[&str]) -> Filter {
    Filter::Select {
        name: name.to_owned(),
        values: values.iter().map(|value| (*value).to_owned()).collect(),
        default: 0,
    }
}

pub(crate) fn filter_list(current_year: i32) -> Vec<Filter> {
    let years = year_values(current_year);
    let years: Vec<(&str, &str)> = years
        .iter()
        .map(|(label, value)| (label.as_str(), value.as_str()))
        .collect();
    vec![
        checkbox_group("Type", TYPES),
        checkbox_group("Genre", GENRES),
        checkbox_group("Status", STATUSES),
        checkbox_group("Year", &years),
        select("Length", MIN_CHAPTER_NAMES),
        select("Sort by", SORT_NAMES),
    ]
}

fn selected_index(changes: &[FilterChange], position: i32, fallback: usize) -> usize {
    changes
        .iter()
        .rev()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|value| usize::try_from(value).ok())
        .unwrap_or(fallback)
}

pub(crate) fn length_value(changes: &[FilterChange]) -> String {
    let index = selected_index(changes, 4, 0);
    MIN_CHAPTER_VALUES
        .get(index)
        .map_or_else(String::new, |value| (*value).to_owned())
}

pub(crate) fn sort_value(changes: &[FilterChange]) -> String {
    let index = selected_index(changes, 5, 0);
    SORT_VALUES
        .get(index)
        .map_or_else(|| SORT_VALUES[0].to_owned(), |value| (*value).to_owned())
}

pub(crate) fn checked_values(
    changes: &[FilterChange],
    position: i32,
    values: &[(&str, &str)],
) -> Vec<String> {
    let mut state: Vec<bool> = vec![false; values.len()];
    for change in changes.iter().filter(|change| change.position == position) {
        if let Some(inner) = change.group_change.as_deref()
            && let Some(checked) = inner.check_box_state
            && let Ok(index) = usize::try_from(inner.position)
            && let Some(slot) = state.get_mut(index)
        {
            *slot = checked;
        }
    }
    values
        .iter()
        .zip(state)
        .filter_map(|((_, value), checked)| checked.then_some((*value).to_owned()))
        .collect()
}

pub(crate) fn year_values(current_year: i32) -> Vec<(String, String)> {
    let mut years: Vec<(String, String)> = Vec::new();
    let mut year = current_year;
    while year >= 2005 {
        years.push((year.to_string(), year.to_string()));
        year -= 1;
    }
    years.extend(
        DECADES
            .iter()
            .map(|(label, value)| ((*label).to_owned(), (*value).to_owned())),
    );
    years
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_the_year_list_from_the_current_year_down() {
        let years = year_values(2020);
        assert_eq!(years.first().map(|(label, _)| label.as_str()), Some("2020"));
        assert_eq!(years.get(15).unwrap().0, "2005");
        assert_eq!(years.get(16).unwrap().0, "2000s");
        assert_eq!(years.last().map(|(label, _)| label.as_str()), Some("1930s"));
        assert_eq!(years.len(), 16 + 8);
    }

    #[test]
    fn reads_select_and_group_values() {
        let length = FilterChange {
            position: 4,
            select_state: Some(3),
            ..FilterChange::default()
        };
        let sort = FilterChange {
            position: 5,
            select_state: Some(2),
            ..FilterChange::default()
        };
        assert_eq!(length_value(&[length]), "5");
        assert_eq!(length_value(&[]), "");
        assert_eq!(sort_value(&[sort]), "release_date");
        assert_eq!(sort_value(&[]), "recently_updated");

        let group = FilterChange {
            position: 0,
            group_change: Some(Box::new(FilterChange {
                position: 4,
                check_box_state: Some(true),
                ..FilterChange::default()
            })),
            ..FilterChange::default()
        };
        assert_eq!(checked_values(&[group], 0, TYPES), vec!["manhwa"]);
        assert_eq!(checked_values(&[], 0, TYPES), Vec::<String>::new());
    }
}
