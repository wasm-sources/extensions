use ext_common::api::{Filter, FilterChange};

pub(crate) const SORTS: &[(&str, &str)] = &[
    ("Son Güncellenen", "latest"),
    ("En Popüler", "popular"),
    ("En Yüksek Puan", "rating"),
    ("A-Z", "title"),
];

pub(crate) const TYPES: &[(&str, &str)] = &[
    ("Tümü", ""),
    ("Manga", "manga"),
    ("Manhwa", "manhwa"),
    ("Manhua", "manhua"),
    ("Çizgi Roman", "comic"),
];

pub(crate) const STATUSES: &[(&str, &str)] = &[
    ("Tümü", ""),
    ("Devam Ediyor", "ongoing"),
    ("Tamamlandı", "completed"),
    ("Ara Verildi", "hiatus"),
];

pub(crate) const GENRES: &[(&str, &str)] = &[
    ("Aksiyon", "Action"),
    ("Macera", "Adventure"),
    ("Komedi", "Comedy"),
    ("Drama", "Drama"),
    ("Fantastik", "Fantasy"),
    ("Tarihi", "Historical"),
    ("Korku", "Horror"),
    ("Isekai", "Isekai"),
    ("Dövüş Sanatları", "Martial Arts"),
    ("Gizem", "Mystery"),
    ("Reenkarnasyon", "Reincarnation"),
    ("Romantik", "Romance"),
    ("Okul", "School"),
    ("Bilim Kurgu", "Sci-Fi"),
    ("Doğaüstü", "Supernatural"),
    ("Gerilim", "Thriller"),
    ("Ecchi", "Ecchi"),
    ("Harem", "Harem"),
    ("Josei", "Josei"),
    ("Yetişkin", "Mature"),
    ("Mecha", "Mecha"),
    ("Psikolojik", "Psychological"),
    ("Seinen", "Seinen"),
    ("Shoujo", "Shoujo"),
    ("Shounen", "Shounen"),
    ("Günlük Yaşam", "Slice of Life"),
    ("Spor", "Sports"),
    ("Trajedi", "Tragedy"),
    ("Webtoon", "Webtoon"),
    ("Manhwa", "Manhwa"),
    ("Manhua", "Manhua"),
];

fn select(name: &str, values: &[(&str, &str)]) -> Filter {
    Filter::Select {
        name: name.to_owned(),
        values: values
            .iter()
            .map(|(label, _)| (*label).to_owned())
            .collect(),
        default: 0,
    }
}

pub(crate) fn filter_list() -> Vec<Filter> {
    vec![
        select("Sıralama", SORTS),
        select("Tür", TYPES),
        select("Durum", STATUSES),
        Filter::Group {
            name: "Kategoriler".to_owned(),
            filters: GENRES
                .iter()
                .map(|(label, _)| Filter::CheckBox {
                    name: (*label).to_owned(),
                    default: false,
                })
                .collect(),
        },
    ]
}

fn select_value(changes: &[FilterChange], position: i32, values: &[(&str, &str)]) -> String {
    let fallback = values.first().map_or("", |(_, value)| *value);
    changes
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .and_then(|index| values.get(index))
        .map_or_else(|| fallback.to_owned(), |(_, value)| (*value).to_owned())
}

pub(crate) fn sort_value(changes: &[FilterChange]) -> String {
    select_value(changes, 0, SORTS)
}

pub(crate) fn type_value(changes: &[FilterChange]) -> String {
    select_value(changes, 1, TYPES)
}

pub(crate) fn status_value(changes: &[FilterChange]) -> String {
    select_value(changes, 2, STATUSES)
}

pub(crate) fn genre_value(changes: &[FilterChange]) -> String {
    let mut state = vec![false; GENRES.len()];
    for change in changes.iter().filter(|change| change.position == 3) {
        if let Some(inner) = change.group_change.as_deref()
            && let Some(checked) = inner.check_box_state
            && let Ok(index) = usize::try_from(inner.position)
            && let Some(slot) = state.get_mut(index)
        {
            *slot = checked;
        }
    }
    GENRES
        .iter()
        .zip(state)
        .filter_map(|((_, value), checked)| checked.then_some(*value))
        .collect::<Vec<_>>()
        .join(",")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_select_values_with_the_first_entry_as_default() {
        let select = |position: i32, index: i32| FilterChange {
            position,
            select_state: Some(index),
            ..FilterChange::default()
        };
        assert_eq!(sort_value(&[select(0, 3)]), "title");
        assert_eq!(sort_value(&[]), "latest");
        assert_eq!(type_value(&[select(1, 2)]), "manhwa");
        assert_eq!(type_value(&[]), "");
        assert_eq!(status_value(&[select(2, 3)]), "hiatus");
        assert_eq!(status_value(&[]), "");
    }

    #[test]
    fn joins_checked_genres_with_commas() {
        let group = FilterChange {
            position: 3,
            group_change: Some(Box::new(FilterChange {
                position: 4,
                check_box_state: Some(true),
                ..FilterChange::default()
            })),
            ..FilterChange::default()
        };
        assert_eq!(genre_value(&[group]), "Fantasy");
        assert_eq!(genre_value(&[]), "");
    }
}
