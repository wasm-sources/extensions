use ext_common::api::{Filter, FilterChange, SortSelection, TriState};
use url::Url;

const SORTS: &[(&str, &str)] = &[
    ("عدد الأصوات", "votes"),
    ("التقييم", "rating"),
    ("عدد الفصول", "chapters"),
    ("الأحدث", "created_at"),
];

const TYPES: &[(&str, &str)] = &[
    ("مانجا", "Manga"),
    ("مانهوا", "Manhwa"),
    ("مانها", "Manhua"),
    ("رواية", "Novel"),
];

const STATUSES: &[(&str, &str)] = &[
    ("مستمرة", "Ongoing"),
    ("مكتملة", "Completed"),
    ("متوقّفة مؤقتًا", "Hiatus"),
    ("ملغاة", "Cancelled"),
];

const AGE_RATINGS: &[(&str, &str)] = &[
    ("للجميع", "For all"),
    ("12+", "12+"),
    ("13+", "13+"),
    ("15+", "15+"),
    ("16+", "16+"),
    ("18+", "18+"),
    ("21+", "21+"),
];

const GENRES: &[(&str, &str)] = &[
    ("أكشن", "Action"),
    ("للبالغين", "Adult"),
    ("مغامرة", "Adventure"),
    ("كوميديا", "Comedy"),
    ("دوجينشي", "Doujinshi"),
    ("دراما", "Drama"),
    ("إتشي", "Ecchi"),
    ("فانتازيا", "Fantasy"),
    ("تبديل الجنس", "Gender Bender"),
    ("حريم", "Harem"),
    ("تاريخي", "Historical"),
    ("رعب", "Horror"),
    ("جوسي", "Josei"),
    ("فنون قتالية", "Martial Arts"),
    ("ناضج", "Mature"),
    ("ميكا", "Mecha"),
    ("غموض", "Mystery"),
    ("نفسي", "Psychological"),
    ("رومانسي", "Romance"),
    ("حياة مدرسية", "School Life"),
    ("خيال علمي", "Sci-fi"),
    ("سينين", "Seinen"),
    ("شوجو", "Shoujo"),
    ("Shoujo Ai", "Shoujo Ai"),
    ("شونين", "Shounen"),
    ("Shounen Ai", "Shounen Ai"),
    ("شريحة من الحياة", "Slice of Life"),
    ("إثارة جنسية", "Smut"),
    ("رياضة", "Sports"),
    ("خارق للطبيعة", "Supernatural"),
    ("مأساة", "Tragedy"),
    ("ياوي", "Yaoi"),
];

fn tri_group(name: &str, items: &[(&str, &str)]) -> Filter {
    Filter::Group {
        name: name.to_owned(),
        filters: items
            .iter()
            .map(|(label, _)| Filter::TriState {
                name: (*label).to_owned(),
                default: TriState::Ignore,
            })
            .collect(),
    }
}

fn check_group(name: &str, items: &[(&str, &str)]) -> Filter {
    Filter::Group {
        name: name.to_owned(),
        filters: items
            .iter()
            .map(|(label, _)| Filter::CheckBox {
                name: (*label).to_owned(),
                default: false,
            })
            .collect(),
    }
}

pub(crate) fn build_filters() -> Vec<Filter> {
    vec![
        Filter::Sort {
            name: "الترتيب".to_owned(),
            values: SORTS.iter().map(|(label, _)| (*label).to_owned()).collect(),
            default: Some(SortSelection {
                index: 0,
                ascending: false,
            }),
        },
        tri_group("النوع", TYPES),
        check_group("الحالة", STATUSES),
        check_group("التصنيف العمري", AGE_RATINGS),
        Filter::Text {
            name: "سنة الإصدار".to_owned(),
            default: String::new(),
        },
        tri_group("التصنيفات", GENRES),
        Filter::CheckBox {
            name: "كل التصنيفات المختارة معًا".to_owned(),
            default: false,
        },
    ]
}

fn group_changes(filters: &[FilterChange], position: i32) -> Vec<&FilterChange> {
    filters
        .iter()
        .filter(|change| change.position == position)
        .filter_map(|change| change.group_change.as_deref())
        .collect()
}

fn apply_tri_group(
    url: &mut Url,
    filters: &[FilterChange],
    position: i32,
    included: &str,
    excluded: &str,
    options: &[(&str, &str)],
) {
    let mut states = vec![TriState::Ignore; options.len()];
    for change in group_changes(filters, position) {
        if let Some(state) = change.tri_state
            && let Ok(index) = usize::try_from(change.position)
            && let Some(slot) = states.get_mut(index)
        {
            *slot = state;
        }
    }
    let mut pairs = url.query_pairs_mut();
    for (state, (_, value)) in states.into_iter().zip(options) {
        match state {
            TriState::Include => {
                pairs.append_pair(included, value);
            }
            TriState::Exclude => {
                pairs.append_pair(excluded, value);
            }
            TriState::Ignore => {}
        }
    }
}

fn apply_check_group(
    url: &mut Url,
    filters: &[FilterChange],
    position: i32,
    param: &str,
    options: &[(&str, &str)],
) {
    let mut states = vec![false; options.len()];
    for change in group_changes(filters, position) {
        if let Some(state) = change.check_box_state
            && let Ok(index) = usize::try_from(change.position)
            && let Some(slot) = states.get_mut(index)
        {
            *slot = state;
        }
    }
    let mut pairs = url.query_pairs_mut();
    for (checked, (_, value)) in states.into_iter().zip(options) {
        if checked {
            pairs.append_pair(param, value);
        }
    }
}

pub(crate) fn apply_filters(url: &mut Url, filters: &[FilterChange]) {
    let sort = filters
        .iter()
        .rev()
        .find(|change| change.position == 0)
        .and_then(|change| change.sort_state.as_ref())
        .copied()
        .unwrap_or(SortSelection {
            index: 0,
            ascending: false,
        });
    let sort_value = usize::try_from(sort.index)
        .ok()
        .and_then(|idx| SORTS.get(idx))
        .map_or("votes", |(_, value)| *value);
    url.query_pairs_mut()
        .append_pair("sort", sort_value)
        .append_pair("order", if sort.ascending { "asc" } else { "desc" });

    apply_tri_group(url, filters, 1, "type", "excludeType", TYPES);
    apply_check_group(url, filters, 2, "status", STATUSES);
    apply_check_group(url, filters, 3, "age", AGE_RATINGS);

    if let Some(year) = filters
        .iter()
        .rev()
        .find(|change| change.position == 4)
        .and_then(|change| change.text_state.as_deref())
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        url.query_pairs_mut().append_pair("year", year);
    }

    apply_tri_group(url, filters, 5, "genre", "excludeGenre", GENRES);

    let strict = filters
        .iter()
        .rev()
        .find(|change| change.position == 6)
        .and_then(|change| change.check_box_state)
        .unwrap_or(false);
    if strict {
        url.query_pairs_mut().append_pair("genreStrict", "1");
    }
}
