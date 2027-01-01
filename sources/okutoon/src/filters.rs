use ext_common::api::{Filter, FilterChange};

use crate::dto::CategoryDto;

pub(crate) const FILTER_HINT: &str = "Tap 'Reset' to load filters";
const SORT_POSITION: usize = 0;
const PERIOD_POSITION: usize = 1;
const STATUS_POSITION: usize = 2;
const TYPE_POSITION: usize = 3;
const FLAG_POSITIONS: [(usize, &str, &str); 3] = [
    (4, "One-shot", "one_shot"),
    (5, "Doujinshi", "doujinshi"),
    (6, "AI çevirilerini gizle", "hide_ai"),
];
const MIN_POSITION: usize = 8;
const MAX_POSITION: usize = 9;
const GENRE_POSITION: usize = 10;

pub(crate) const DEFAULT_SORT: usize = 2;
pub(crate) const DEFAULT_PERIOD: usize = 0;

pub(crate) const SORT_OPTIONS: &[(&str, &str)] = &[
    ("En yeni", "newest"),
    ("Son güncellenen", "updated"),
    ("En popüler", "popular"),
    ("En yüksek puan", "rating"),
    ("A-Z", "az"),
];
const PERIOD_OPTIONS: &[(&str, &str)] = &[
    ("Bugün", "daily"),
    ("Haftalık", "weekly"),
    ("Aylık", "monthly"),
    ("Tüm zamanlar", "all_time"),
];
const STATUS_OPTIONS: &[(&str, &str)] = &[
    ("Her durum", ""),
    ("Devam ediyor", "ongoing"),
    ("Tamamlandı", "completed"),
    ("Ara verildi", "hiatus"),
];
const TYPE_OPTIONS: &[(&str, &str)] = &[("Tümü", ""), ("Manga", "manga"), ("Webtoon", "webtoon")];

pub(crate) fn filter_list(genres: Option<&[CategoryDto]>) -> Vec<Filter> {
    let mut filters = vec![
        select("Sıralama", SORT_OPTIONS, DEFAULT_SORT),
        select("Popülerlik dönemi", PERIOD_OPTIONS, DEFAULT_PERIOD),
        select("Durum", STATUS_OPTIONS, 0),
        select("Tip", TYPE_OPTIONS, 0),
    ];
    filters.extend(FLAG_POSITIONS.iter().map(|(_, name, _)| Filter::CheckBox {
        name: (*name).to_owned(),
        default: false,
    }));
    filters.push(Filter::Separator {
        name: String::new(),
    });
    filters.extend(["En az bölüm", "En fazla bölüm"].map(|name| Filter::Text {
        name: name.to_owned(),
        default: String::new(),
    }));
    match genres {
        Some(genres) => filters.push(Filter::Group {
            name: "Türler".to_owned(),
            filters: genres
                .iter()
                .map(|genre| Filter::CheckBox {
                    name: genre.name.clone(),
                    default: false,
                })
                .collect(),
        }),
        None => filters.extend([
            Filter::Separator {
                name: String::new(),
            },
            Filter::Header {
                name: FILTER_HINT.to_owned(),
            },
        ]),
    }
    filters
}

fn select(name: &str, options: &[(&str, &str)], default: usize) -> Filter {
    Filter::Select {
        name: name.to_owned(),
        values: options
            .iter()
            .map(|(label, _)| (*label).to_owned())
            .collect(),
        default: i32::try_from(default).unwrap_or(0),
    }
}

pub(crate) fn browse_params(
    changes: &[FilterChange],
    genres: &[CategoryDto],
) -> Vec<(&'static str, String)> {
    let mut params = Vec::new();
    let sort = option_value(changes, SORT_POSITION, SORT_OPTIONS, DEFAULT_SORT);
    params.push(("sort", sort.to_owned()));
    let period = option_value(changes, PERIOD_POSITION, PERIOD_OPTIONS, DEFAULT_PERIOD);
    params.push(("period", period.to_owned()));
    push_non_empty(
        &mut params,
        "status",
        option_value(changes, STATUS_POSITION, STATUS_OPTIONS, 0),
    );
    push_non_empty(
        &mut params,
        "type",
        option_value(changes, TYPE_POSITION, TYPE_OPTIONS, 0),
    );
    for (position, _, param) in FLAG_POSITIONS {
        if checked(changes, position) {
            params.push((param, "1".to_owned()));
        }
    }
    if let Some(min) = chapter_count(changes, MIN_POSITION) {
        params.push(("min_chapters", min));
    }
    if let Some(max) = chapter_count(changes, MAX_POSITION) {
        params.push(("max_chapters", max));
    }
    for slug in checked_genres(changes, genres) {
        params.push(("categories[]", slug));
    }
    params
}

fn push_non_empty(params: &mut Vec<(&'static str, String)>, key: &'static str, value: &str) {
    if !value.is_empty() {
        params.push((key, value.to_owned()));
    }
}

fn option_value(
    changes: &[FilterChange],
    at: usize,
    options: &[(&str, &'static str)],
    default: usize,
) -> &'static str {
    let index = select_index(changes, at).unwrap_or(default);
    options.get(index).map_or("", |(_, value)| value)
}

fn select_index(changes: &[FilterChange], at: usize) -> Option<usize> {
    changes
        .iter()
        .filter(|change| position(change) == Some(at))
        .find_map(|change| {
            change
                .select_state
                .and_then(|index| usize::try_from(index).ok())
        })
}

fn checked(changes: &[FilterChange], at: usize) -> bool {
    changes
        .iter()
        .filter(|change| position(change) == Some(at))
        .any(|change| change.check_box_state == Some(true))
}

fn chapter_count(changes: &[FilterChange], at: usize) -> Option<String> {
    changes
        .iter()
        .filter(|change| position(change) == Some(at))
        .find_map(|change| {
            change
                .text_state
                .as_deref()?
                .trim()
                .parse::<i64>()
                .ok()
                .map(|count| count.to_string())
        })
}

fn checked_genres(changes: &[FilterChange], genres: &[CategoryDto]) -> Vec<String> {
    let mut state = vec![false; genres.len()];
    for change in changes
        .iter()
        .filter(|change| position(change) == Some(GENRE_POSITION))
    {
        let Some(inner) = change.group_change.as_deref() else {
            continue;
        };
        let Some(checked) = inner.check_box_state else {
            continue;
        };
        if let Ok(index) = usize::try_from(inner.position)
            && let Some(slot) = state.get_mut(index)
        {
            *slot = checked;
        }
    }
    genres
        .iter()
        .zip(state)
        .filter(|(_, checked)| *checked)
        .map(|(genre, _)| genre.slug.clone())
        .collect()
}

fn position(change: &FilterChange) -> Option<usize> {
    usize::try_from(change.position).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn untouched_filters_keep_their_defaults() {
        let params = browse_params(&[], &[]);
        assert_eq!(
            params,
            vec![
                ("sort", "popular".to_owned()),
                ("period", "daily".to_owned()),
            ]
        );
    }

    #[test]
    fn chapter_counts_are_trimmed_integers() {
        let changes = [FilterChange {
            position: 8,
            text_state: Some(" 007 ".to_owned()),
            ..FilterChange::default()
        }];
        assert_eq!(chapter_count(&changes, MIN_POSITION).as_deref(), Some("7"));
        assert_eq!(chapter_count(&changes, MAX_POSITION), None);
    }
}
