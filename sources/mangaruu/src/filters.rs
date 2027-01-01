use ext_common::api::{Filter, FilterChange};

const LISTS: &[(&str, &str); 7] = &[
    ("今週の人気", "top/last7Days.json"),
    ("今月の人気", "top/last30Days.json"),
    ("急上昇", "top/rising.json"),
    ("殿堂入り", "top/lifetime.json"),
    ("新着", "newest"),
    ("連載中", "on-going"),
    ("完結", "complete"),
];

const GENRE_FILTER_POSITION: i32 = 4;

#[derive(Clone)]
pub(crate) struct Genre {
    pub name: String,
    pub slug: String,
    pub id: i32,
    pub total: i32,
}

pub(crate) fn build_filter_list(genres: Option<&[Genre]>) -> Vec<Filter> {
    let mut filters = vec![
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
        for genre in items {
            values.push(format!("{} ({})", genre.name, genre.total));
        }
        filters.push(Filter::Select {
            name: "ジャンル".to_owned(),
            values,
            default: 0,
        });
    } else {
        filters.push(Filter::Separator {
            name: String::new(),
        });
        filters.push(Filter::Header {
            name: "「リセット」をタップしてフィルターを読み込む".to_owned(),
        });
    }
    filters
}

pub(crate) fn selected_list_path(filters: &[FilterChange]) -> &'static str {
    let index = filters
        .iter()
        .find(|change| change.position == 0)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .unwrap_or(0);
    LISTS.get(index).map_or(LISTS[0].1, |entry| entry.1)
}

pub(crate) fn selected_genre<'a>(
    filters: &[FilterChange],
    genres: Option<&'a [Genre]>,
) -> Option<&'a Genre> {
    let list = genres?;
    let state = filters
        .iter()
        .find(|change| change.position == GENRE_FILTER_POSITION)
        .and_then(|change| change.select_state)?;
    let index = usize::try_from(state).ok()?.checked_sub(1)?;
    list.get(index)
}
