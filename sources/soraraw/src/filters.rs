use std::collections::{HashMap, HashSet};

use ext_common::api::{Filter, FilterChange};

use crate::dto::GenreDto;

pub(crate) const LISTS: &[(&str, &str); 7] = &[
    ("今週の人気", "top/last7Days.json"),
    ("今月の人気", "top/last30Days.json"),
    ("急上昇", "top/rising.json"),
    ("殿堂入り", "top/lifetime.json"),
    ("新着", "newest"),
    ("連載中", "on-going"),
    ("完結", "complete"),
];

#[derive(Clone)]
pub(crate) struct Genre {
    pub name: String,
    pub slug: String,
    pub ids: HashSet<i32>,
    pub total: i32,
}

pub(crate) fn build_genres(raw: &[GenreDto], show_adult: bool) -> Vec<Genre> {
    let mut grouped: HashMap<&str, Vec<&GenreDto>> = HashMap::new();
    for entry in raw {
        if !entry.slug.is_empty() && (show_adult || !entry.is_adult()) {
            grouped.entry(entry.slug.as_str()).or_default().push(entry);
        }
    }
    let mut genres: Vec<Genre> = grouped
        .into_iter()
        .filter_map(|(slug, entries)| {
            let main = entries.iter().max_by_key(|item| item.total)?;
            let ids = entries.iter().map(|item| item.id).collect();
            let total = entries.iter().map(|item| item.total).sum();
            Some(Genre {
                name: main.name.clone(),
                slug: slug.to_owned(),
                ids,
                total,
            })
        })
        .collect();
    genres.sort_by_key(|item| std::cmp::Reverse(item.total));
    genres
}

pub(crate) fn build_filter_list(genres: Option<&[Genre]>) -> Vec<Filter> {
    let mut list = vec![
        Filter::Select {
            name: "一覧".to_owned(),
            values: LISTS.iter().map(|(label, _)| (*label).to_owned()).collect(),
            default: 0,
        },
        Filter::Separator {
            name: String::new(),
        },
        Filter::Header {
            name: "ジャンルを選ぶと一覧より優先されます".to_owned(),
        },
        Filter::Header {
            name: "キーワード検索ではジャンルのみ使われます".to_owned(),
        },
    ];
    if let Some(items) = genres {
        let mut values = Vec::with_capacity(items.len() + 1);
        values.push("すべて".to_owned());
        for item in items {
            values.push(format!("{} ({})", item.name, item.total));
        }
        list.push(Filter::Select {
            name: "ジャンル".to_owned(),
            values,
            default: 0,
        });
    } else {
        list.push(Filter::Separator {
            name: String::new(),
        });
        list.push(Filter::Header {
            name: "「リセット」をタップしてフィルターを読み込む".to_owned(),
        });
    }
    list
}

pub(crate) fn selected_list_path(filters: &[FilterChange]) -> &'static str {
    let index = filters
        .iter()
        .find_map(|change| {
            (change.position == 0)
                .then_some(change.select_state)
                .flatten()
                .and_then(|state| usize::try_from(state).ok())
        })
        .unwrap_or(0);
    LISTS.get(index).map_or(LISTS[0].1, |(_, path)| *path)
}

pub(crate) fn selected_genre<'a>(
    filters: &[FilterChange],
    genres: &'a [Genre],
) -> Option<&'a Genre> {
    let state = filters.iter().find_map(|change| {
        (change.position == 4)
            .then_some(change.select_state)
            .flatten()
            .and_then(|state| usize::try_from(state).ok())
    })?;
    if state == 0 {
        return None;
    }
    genres.get(state - 1)
}
