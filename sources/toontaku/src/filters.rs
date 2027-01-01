use ext_common::api::{Filter, FilterChange};
use serde::Deserialize;

pub(crate) const SORTS: [(&str, (&str, &str)); 3] = [
    ("Popülerlik", ("totalViews", "desc")),
    ("Yeni eklenen", ("createdAt", "desc")),
    ("A-Z", ("title", "asc")),
];

pub(crate) const TYPES: [(&str, &str); 4] = [
    ("Tümü", ""),
    ("Manga", "MANGA"),
    ("Manhwa", "MANHWA"),
    ("Manhua", "MANHUA"),
];

pub(crate) const STATUSES: [(&str, &str); 5] = [
    ("Tümü", ""),
    ("Devam Ediyor", "DEVAM_EDIYOR"),
    ("Tamamlandı", "TAMAMLANDI"),
    ("Durakladı", "DURAKLADI"),
    ("Bırakıldı", "BIRAKILDI"),
];

#[derive(Deserialize)]
pub(crate) struct Genres {
    pub genres: Vec<Genre>,
}

#[derive(Deserialize)]
pub(crate) struct Genre {
    pub slug: String,
    name: String,
}

pub(crate) fn build(genres: Option<&[Genre]>) -> Vec<Filter> {
    let mut filters = vec![
        select("Sıralama", &SORTS),
        select("Tür", &TYPES),
        select("Durum", &STATUSES),
        Filter::CheckBox {
            name: "Sadece ücretsiz seriler".to_owned(),
            default: false,
        },
    ];
    match genres {
        Some(genres) if !genres.is_empty() => filters.push(Filter::Group {
            name: "Kategoriler".to_owned(),
            filters: genres
                .iter()
                .map(|genre| Filter::CheckBox {
                    name: genre.name.clone(),
                    default: false,
                })
                .collect(),
        }),
        Some(_) => {}
        None => filters.extend([
            Filter::Separator {
                name: String::new(),
            },
            Filter::Header {
                name: "Tap 'Reset' to load filters".to_owned(),
            },
        ]),
    }
    filters
}

fn select<T>(name: &str, choices: &[(&str, T)]) -> Filter {
    Filter::Select {
        name: name.to_owned(),
        values: choices
            .iter()
            .map(|(label, _)| (*label).to_owned())
            .collect(),
        default: 0,
    }
}

pub(crate) fn selection<T: Copy>(
    changes: &[FilterChange],
    position: i32,
    choices: &[(&str, T)],
) -> Option<T> {
    let (_, value) = changes
        .iter()
        .rev()
        .find(|change| change.position == position)?
        .select_state
        .and_then(|index| usize::try_from(index).ok())
        .and_then(|index| choices.get(index))?;
    Some(*value)
}

pub(crate) fn genres(changes: &[FilterChange], genres: &[Genre]) -> String {
    let mut selected = vec![false; genres.len()];
    for change in changes
        .iter()
        .filter(|change| change.position == 4)
        .filter_map(|change| change.group_change.as_deref())
    {
        if let Ok(index) = usize::try_from(change.position)
            && let Some(slot) = selected.get_mut(index)
            && let Some(state) = change.check_box_state
        {
            *slot = state;
        }
    }
    genres
        .iter()
        .zip(selected)
        .filter_map(|(genre, enabled)| enabled.then_some(genre.slug.as_str()))
        .collect::<Vec<_>>()
        .join(",")
}
