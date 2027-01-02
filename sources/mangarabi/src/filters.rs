use ext_common::api::{Filter, FilterChange};
use url::Url;

use crate::dto::GenreDto;

const FILTER_FETCH_HINT: &str = "اضغط على 'إعادة تعيين' لتحميل الفلاتر";

pub(crate) const TYPES: &[(&str, &str)] = &[
    ("manga", "مانجا"),
    ("manhwa", "مانهوا"),
    ("manhua", "مانها"),
    ("webtoon", "ويبتون"),
    ("comic", "كوميكس"),
];

const SORTS: &[(Option<&str>, &str)] = &[
    (None, "آخر التحديثات"),
    (Some("popular"), "الأكثر قراءة"),
    (Some("followers"), "الأكثر متابعة"),
    (Some("newest"), "الأحدث إضافة"),
    (Some("rating"), "الأعلى تقييمًا"),
];

const TYPE_OPTIONS: &[(Option<&str>, &str)] = &[
    (None, "كل الأنواع"),
    (Some("manga"), "مانجا"),
    (Some("manhwa"), "مانهوا"),
    (Some("manhua"), "مانها"),
    (Some("webtoon"), "ويبتون"),
    (Some("comic"), "كوميكس"),
];

const STATUS_OPTIONS: &[(Option<&str>, &str)] = &[
    (None, "كل الحالات"),
    (Some("ongoing"), "مستمرة"),
    (Some("completed"), "مكتملة"),
    (Some("hiatus"), "متوقفة مؤقتًا"),
    (Some("cancelled"), "ملغاة"),
];

pub(crate) fn type_label(key: &str) -> Option<&'static str> {
    TYPES
        .iter()
        .find(|(slug, _)| *slug == key)
        .map(|(_, label)| *label)
}

pub(crate) fn build_filters(genres: Option<&[GenreDto]>) -> Vec<Filter> {
    let mut filters = vec![
        Filter::Header {
            name: "البحث بالاسم يتجاهل الفلاتر".to_owned(),
        },
        Filter::Select {
            name: "الترتيب".to_owned(),
            values: SORTS.iter().map(|(_, label)| (*label).to_owned()).collect(),
            default: 0,
        },
        Filter::Select {
            name: "النوع".to_owned(),
            values: TYPE_OPTIONS
                .iter()
                .map(|(_, label)| (*label).to_owned())
                .collect(),
            default: 0,
        },
        Filter::Select {
            name: "الحالة".to_owned(),
            values: STATUS_OPTIONS
                .iter()
                .map(|(_, label)| (*label).to_owned())
                .collect(),
            default: 0,
        },
    ];
    if let Some(items) = genres {
        let mut values = Vec::with_capacity(items.len() + 1);
        values.push("كل التصنيفات".to_owned());
        values.extend(items.iter().map(|genre| genre.name.clone()));
        filters.push(Filter::Select {
            name: "التصنيف".to_owned(),
            values,
            default: 0,
        });
    } else {
        filters.push(Filter::Separator {
            name: String::new(),
        });
        filters.push(Filter::Header {
            name: FILTER_FETCH_HINT.to_owned(),
        });
    }
    filters
}

fn select_index(filters: &[FilterChange], position: i32) -> usize {
    filters
        .iter()
        .rev()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .unwrap_or(0)
}

pub(crate) fn apply_filters(url: &mut Url, filters: &[FilterChange], genres: Option<&[GenreDto]>) {
    let mut pairs = url.query_pairs_mut();
    if let Some((Some(value), _)) = SORTS.get(select_index(filters, 1)) {
        pairs.append_pair("sort", value);
    }
    if let Some((Some(value), _)) = TYPE_OPTIONS.get(select_index(filters, 2)) {
        pairs.append_pair("type", value);
    }
    if let Some((Some(value), _)) = STATUS_OPTIONS.get(select_index(filters, 3)) {
        pairs.append_pair("status", value);
    }
    if let Some(items) = genres {
        let idx = select_index(filters, 4);
        if let Some(genre) = idx.checked_sub(1).and_then(|pos| items.get(pos)) {
            pairs.append_pair("genre", &genre.slug);
        }
    }
}
