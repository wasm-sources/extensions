use ext_common::api::{Filter, FilterChange};
use url::Url;

use crate::sites::{Quirk, Site};

const FILTER_HINT: &str = "Tap 'Reset' to load filters";

const MGREAD_TYPES: &[(&str, &str)] = &[
    ("All Types", ""),
    ("Comic", "comic"),
    ("Oneshot", "oneshot"),
];
const MGREAD_STATUS: &[(&str, &str)] = &[
    ("All Status", ""),
    ("Ongoing", "ongoing"),
    ("Season End", "season_end"),
    ("Completed", "completed"),
    ("Source Hiatus", "source_hiatus"),
    ("Caught Up", "caught_up"),
    ("Dropped", "dropped"),
];
const MGREAD_AGE: &[(&str, &str)] = &[
    ("All Ages", ""),
    ("All ages", "all"),
    ("13+", "13+"),
    ("16+", "16+"),
    ("18+", "18+"),
];
const MGREAD_RATING_MIN: &[(&str, &str)] = &[
    ("Min", "0"),
    ("1 star", "1"),
    ("2 stars", "2"),
    ("3 stars", "3"),
    ("4 stars", "4"),
    ("5 stars", "5"),
];
const MGREAD_RATING_MAX: &[(&str, &str)] = &[
    ("Max", "6"),
    ("1 star", "1"),
    ("2 stars", "2"),
    ("3 stars", "3"),
    ("4 stars", "4"),
    ("5 stars", "5"),
];
const MGREAD_SORT: &[(&str, &str)] = &[
    ("Latest Updated", "updated"),
    ("Newest", "new"),
    ("Oldest", "old"),
    ("Most Views", "views"),
    ("Daily Views", "views_day"),
    ("Weekly Views", "views_week"),
    ("Monthly Views", "views_month"),
    ("Highest Rating", "rating"),
    ("Most Power Stone", "power"),
    ("Most Followers", "follow"),
];

const MEOSSS_STATUS: &[(&str, &str)] = &[
    ("Tất cả", ""),
    ("Đang tiến hành", "ongoing"),
    ("Kết thúc mùa", "season_end"),
    ("Trọn bộ", "completed"),
    ("Nguồn tạm ngưng", "source_hiatus"),
    ("Đã theo kịp", "caught_up"),
    ("Bị hủy", "dropped"),
];
const MEOSSS_AGE: &[(&str, &str)] = &[
    ("Tất cả", ""),
    ("Mọi lứa tuổi", "all"),
    ("13+", "13+"),
    ("16+", "16+"),
    ("18+", "18+"),
];
const MEOSSS_SORT: &[(&str, &str)] = &[
    ("Mới cập nhật", "updated"),
    ("Mới nhất", "new"),
    ("Cũ nhất", "old"),
    ("Nhiều lượt xem nhất", "views"),
    ("Lượt xem hôm nay", "views_day"),
    ("Lượt xem tuần này", "views_week"),
    ("Lượt xem tháng này", "views_month"),
    ("Đánh giá cao nhất", "rating"),
    ("Opal nhiều nhất", "power"),
    ("Nhiều người theo dõi nhất", "follow"),
];

const SANGCHANH_TYPES: &[(&str, &str)] = &[
    ("Tất cả", ""),
    ("Truyện tranh", "comic"),
    ("Tiểu thuyết", "novel"),
    ("Oneshot", "oneshot"),
];
const SANGCHANH_SORT: &[(&str, &str)] = &[
    ("Mới cập nhật", "updated"),
    ("Mới nhất", "new"),
    ("Cũ nhất", "old"),
    ("Nhiều lượt xem nhất", "views"),
    ("Lượt xem hôm nay", "views_day"),
    ("Lượt xem tuần này", "views_week"),
    ("Lượt xem tháng này", "views_month"),
    ("Đánh giá cao nhất", "rating"),
    ("Nhiều Thần Chú nhất", "power"),
    ("Nhiều người theo dõi nhất", "follow"),
];

fn select_filter(name: &str, options: &[(&str, &str)]) -> Filter {
    Filter::Select {
        name: name.to_owned(),
        values: options
            .iter()
            .map(|(label, _)| (*label).to_owned())
            .collect(),
        default: 0,
    }
}

fn checkbox_group(name: &str, genres: &[(String, String)]) -> Filter {
    Filter::Group {
        name: name.to_owned(),
        filters: genres
            .iter()
            .map(|(label, _)| Filter::CheckBox {
                name: label.clone(),
                default: false,
            })
            .collect(),
    }
}

pub(crate) fn build_filters(site: &Site, genres: Option<&[(String, String)]>) -> Vec<Filter> {
    let Some(genres) = genres else {
        let mut out = build_static_filters(site);
        out.push(Filter::Header {
            name: FILTER_HINT.to_owned(),
        });
        return out;
    };

    if site.has_quirk(Quirk::MgreadAdvancedFilter) {
        let mut out = build_mgread_static();
        if !genres.is_empty() {
            out.push(checkbox_group("Genres", genres));
        }
        return out;
    }
    if site.has_quirk(Quirk::MeosssAdvancedFilter) {
        let mut out = Vec::new();
        if !genres.is_empty() {
            out.push(checkbox_group("Thể loại", genres));
        }
        out.extend(build_meosss_static());
        return out;
    }
    if site.has_quirk(Quirk::SangChanhAdvancedFilter) {
        let mut out = build_sangchanh_static();
        if !genres.is_empty() {
            out.push(checkbox_group("Thể loại", genres));
        }
        return out;
    }
    if genres.is_empty() {
        return Vec::new();
    }
    let mut values = vec![site.all_genres_label.clone()];
    values.extend(genres.iter().map(|(name, _)| name.clone()));
    vec![Filter::Select {
        name: site.genre_filter_name.clone(),
        values,
        default: 0,
    }]
}

fn build_static_filters(site: &Site) -> Vec<Filter> {
    if site.has_quirk(Quirk::MgreadAdvancedFilter) {
        return build_mgread_static();
    }
    if site.has_quirk(Quirk::MeosssAdvancedFilter) {
        return build_meosss_static();
    }
    if site.has_quirk(Quirk::SangChanhAdvancedFilter) {
        return build_sangchanh_static();
    }
    Vec::new()
}

fn build_mgread_static() -> Vec<Filter> {
    vec![
        Filter::Header {
            name: "Filters are only applied when the search text is empty.".to_owned(),
        },
        select_filter("Type", MGREAD_TYPES),
        select_filter("Status", MGREAD_STATUS),
        select_filter("Age Rating", MGREAD_AGE),
        select_filter("Minimum Rating", MGREAD_RATING_MIN),
        select_filter("Maximum Rating", MGREAD_RATING_MAX),
        select_filter("Sort By", MGREAD_SORT),
    ]
}

fn build_meosss_static() -> Vec<Filter> {
    vec![
        select_filter("Tình trạng", MEOSSS_STATUS),
        select_filter("Độ tuổi", MEOSSS_AGE),
        select_filter("Sắp xếp", MEOSSS_SORT),
    ]
}

fn build_sangchanh_static() -> Vec<Filter> {
    vec![
        select_filter("Loại truyện", SANGCHANH_TYPES),
        select_filter("Trạng thái", MEOSSS_STATUS),
        select_filter("Độ tuổi", MEOSSS_AGE),
        select_filter("Sắp xếp", SANGCHANH_SORT),
    ]
}

fn select_index(changes: &[FilterChange], position: i32) -> usize {
    changes
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|value| usize::try_from(value).ok())
        .unwrap_or(0)
}

fn selected_group_values<'a>(
    changes: &[FilterChange],
    position: i32,
    genres: &'a [(String, String)],
) -> Vec<&'a str> {
    let mut checked = vec![false; genres.len()];
    for change in changes {
        if change.position == position
            && let Some(inner) = change.group_change.as_deref()
            && let Some(val) = inner.check_box_state
            && let Ok(idx) = usize::try_from(inner.position)
            && let Some(slot) = checked.get_mut(idx)
        {
            *slot = val;
        }
    }
    genres
        .iter()
        .zip(checked)
        .filter_map(|((_, value), is_on)| is_on.then_some(value.as_str()))
        .collect()
}

type SelectSpec = (i32, &'static str, &'static [(&'static str, &'static str)]);

pub(crate) fn apply_mgread_filters(
    url: &mut Url,
    changes: &[FilterChange],
    genres: &[(String, String)],
) {
    let selects: &[SelectSpec] = &[
        (1, "type", MGREAD_TYPES),
        (2, "status", MGREAD_STATUS),
        (3, "age_rating", MGREAD_AGE),
        (4, "rating_min", MGREAD_RATING_MIN),
        (5, "rating_max", MGREAD_RATING_MAX),
        (6, "sort", MGREAD_SORT),
    ];
    let mut pairs = url.query_pairs_mut();
    for &(pos, key, options) in selects {
        if let Some((_, val)) = options.get(select_index(changes, pos))
            && !val.is_empty()
        {
            pairs.append_pair(key, val);
        }
    }
    for value in selected_group_values(changes, 7, genres) {
        pairs.append_pair("genre[]", value);
    }
}

pub(crate) fn apply_meosss_filters(
    url: &mut Url,
    changes: &[FilterChange],
    genres: &[(String, String)],
) {
    let offset = i32::from(!genres.is_empty());
    let mut pairs = url.query_pairs_mut();
    if !genres.is_empty() {
        for value in selected_group_values(changes, 0, genres) {
            pairs.append_pair("genre[]", value);
        }
    }
    if let Some((_, val)) = MEOSSS_STATUS.get(select_index(changes, offset))
        && !val.is_empty()
    {
        pairs.append_pair("status", val);
    }
    if let Some((_, val)) = MEOSSS_AGE.get(select_index(changes, offset + 1))
        && !val.is_empty()
    {
        pairs.append_pair("age_rating", val);
    }
    if let Some((_, val)) = MEOSSS_SORT.get(select_index(changes, offset + 2)) {
        pairs.append_pair("sort", val);
    }
}

pub(crate) fn apply_sangchanh_filters(
    url: &mut Url,
    changes: &[FilterChange],
    genres: &[(String, String)],
) {
    let type_val = SANGCHANH_TYPES
        .get(select_index(changes, 0))
        .map_or("", |(_, v)| *v);
    let status_val = MEOSSS_STATUS
        .get(select_index(changes, 1))
        .map_or("", |(_, v)| *v);
    let age_val = MEOSSS_AGE
        .get(select_index(changes, 2))
        .map_or("", |(_, v)| *v);
    let sort_val = SANGCHANH_SORT
        .get(select_index(changes, 3))
        .map_or("updated", |(_, v)| *v);

    let mut pairs = url.query_pairs_mut();
    pairs.append_pair("type", type_val);
    pairs.append_pair("status", status_val);
    pairs.append_pair("age_rating", age_val);
    for value in selected_group_values(changes, 4, genres) {
        pairs.append_pair("genre[]", value);
    }
    pairs.append_pair("team", "");
    pairs.append_pair("rating_min", "0");
    pairs.append_pair("rating_max", "6");
    pairs.append_pair("sort", sort_val);
}

pub(crate) fn default_genre_path(
    changes: &[FilterChange],
    genres: &[(String, String)],
) -> Option<String> {
    let idx = select_index(changes, 0);
    if idx == 0 {
        return None;
    }
    genres.get(idx - 1).map(|(_, path)| path.clone())
}
