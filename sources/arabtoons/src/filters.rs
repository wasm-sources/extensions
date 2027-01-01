use ext_common::api::{Filter, FilterChange, SortSelection, TriState};
use serde::Deserialize;
use url::form_urlencoded::Serializer;

#[derive(Deserialize)]
pub(crate) struct Genre {
    label: String,
    value: i32,
}

const SORT: &[(&str, &str); 11] = &[
    ("أفضل تطابق", "match"),
    ("آخر فصل", "last_chapter_published_at"),
    ("تاريخ الإضافة", "created_at"),
    ("الأعلى تقييماً", "average_rating"),
    ("المشاهدات", "views_count"),
    ("مشاهدات 90 يوم", "views_90d"),
    ("مشاهدات 30 يوم", "views_30d"),
    ("مشاهدات أسبوع", "views_7d"),
    ("المتابعين", "followers_count"),
    ("الاسم", "title"),
    ("سنة الإصدار", "year"),
];
const TYPES: &[(&str, i32)] = &[("مانجا", 1), ("مانهوا", 2), ("كوميكس", 3)];
const STATUS: &[(&str, i32)] = &[("مستمر", 1), ("مكتمل", 2), ("متوقف", 4), ("ملغى", 3)];

fn group(name: &str, options: &[(&str, i32)]) -> Filter {
    Filter::Group {
        name: name.into(),
        filters: options
            .iter()
            .map(|(label, _)| Filter::CheckBox {
                name: (*label).into(),
                default: false,
            })
            .collect(),
    }
}

pub(crate) fn list(genres: Option<&[Genre]>) -> Vec<Filter> {
    let mut filters = vec![
        Filter::Sort {
            name: "الترتيب حسب".into(),
            values: SORT.iter().map(|(label, _)| (*label).into()).collect(),
            default: Some(SortSelection {
                index: 0,
                ascending: false,
            }),
        },
        group("النوع", TYPES),
        group("الحالة", STATUS),
    ];
    match genres {
        None => filters.extend([
            Filter::Separator {
                name: String::new(),
            },
            Filter::Header {
                name: "اضغط على 'إعادة تعيين' لتحميل الفلاتر".into(),
            },
        ]),
        Some([]) => {}
        Some(items) => filters.extend([
            Filter::Group {
                name: "التصنيفات".into(),
                filters: items
                    .iter()
                    .map(|g| Filter::TriState {
                        name: g.label.clone(),
                        default: TriState::Ignore,
                    })
                    .collect(),
            },
            Filter::Select {
                name: "مطابقة التصنيفات".into(),
                values: vec!["أو".into(), "و".into()],
                default: 0,
            },
        ]),
    }
    filters
}

pub(crate) fn search(page: i32, query: &str, changes: &[FilterChange], genres: &[Genre]) -> String {
    let mut params = Serializer::new(String::new());
    params.append_pair("page", &page.to_string());
    if !query.trim().is_empty() {
        params.append_pair("keyword", query);
    }
    let change = |pos| changes.iter().rev().find(|c| c.position == pos);
    let sort = change(0).and_then(|c| c.sort_state);
    let index = sort
        .and_then(|s| usize::try_from(s.index).ok())
        .unwrap_or_default();
    params.append_pair("sort", SORT.get(index).unwrap_or(&SORT[0]).1);
    if sort.is_some_and(|s| s.ascending) {
        params.append_pair("direction", "asc");
    }
    let inner = |pos, i: usize| {
        changes
            .iter()
            .rev()
            .filter(|c| c.position == pos)
            .filter_map(|c| c.group_change.as_deref())
            .find(|c| usize::try_from(c.position) == Ok(i))
    };
    for (pos, key, options) in [(1, "type", TYPES), (2, "status", STATUS)] {
        let values = options
            .iter()
            .enumerate()
            .filter(|(i, _)| inner(pos, *i).and_then(|c| c.check_box_state) == Some(true))
            .map(|(_, (_, id))| id.to_string())
            .collect::<Vec<_>>();
        if !values.is_empty() {
            params.append_pair(key, &values.join(","));
        }
    }
    for (key, state) in [
        ("genres", TriState::Include),
        ("genres_ex", TriState::Exclude),
    ] {
        let values = genres
            .iter()
            .enumerate()
            .filter(|(i, _)| inner(3, *i).and_then(|c| c.tri_state) == Some(state))
            .map(|(_, g)| g.value.to_string())
            .collect::<Vec<_>>();
        if !values.is_empty() {
            params.append_pair(key, &values.join(","));
        }
    }
    if !genres.is_empty() && change(4).and_then(|c| c.select_state) == Some(1) {
        params.append_pair("genres_mode", "and");
    }
    params.finish().replace('+', "%20").replace('*', "%2A")
}
