use ext_common::api::{Filter, FilterChange};

const FILTER_HINT: &str = "Tap 'Reset' to load filters";

pub(crate) fn build_filters(genres: Option<&[(String, String)]>) -> Vec<Filter> {
    let mut filters = vec![Filter::Header {
        name: "關鍵字搜尋時不使用篩選".to_owned(),
    }];
    if let Some(items) = genres {
        let mut values = Vec::with_capacity(items.len() + 1);
        values.push("全部".to_owned());
        values.extend(items.iter().map(|(name, _)| name.clone()));
        filters.push(Filter::Select {
            name: "分類".to_owned(),
            values,
            default: 0,
        });
    }
    filters.push(Filter::CheckBox {
        name: "已完結".to_owned(),
        default: false,
    });
    if genres.is_none() {
        filters.push(Filter::Separator {
            name: String::new(),
        });
        filters.push(Filter::Header {
            name: FILTER_HINT.to_owned(),
        });
    }
    filters
}

pub(crate) fn apply_filters(
    changes: &[FilterChange],
    genres: Option<&[(String, String)]>,
) -> Vec<(String, String)> {
    let has_genres = genres.is_some();
    let genre_pos = has_genres.then_some(1);
    let completed_pos = if has_genres { 2 } else { 1 };
    let mut genre_val: Option<String> = None;
    let mut completed = false;
    for change in changes {
        if Some(change.position) == genre_pos
            && let Some(items) = genres
            && let Some(idx) = change.select_state
            && idx > 0
            && let Ok(index) = usize::try_from(idx - 1)
            && let Some((_, id)) = items.get(index)
        {
            genre_val = Some(id.clone());
        } else if change.position == completed_pos && change.check_box_state == Some(true) {
            completed = true;
        }
    }
    let mut params = Vec::new();
    if let Some(genre) = genre_val {
        params.push(("type".to_owned(), genre));
    }
    if completed {
        params.push(("is_end".to_owned(), "1".to_owned()));
    }
    params
}
