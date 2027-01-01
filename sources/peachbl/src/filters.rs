use ext_common::api::{Filter, FilterChange};

pub(crate) const SORTS: &[(&str, &str)] = &[
    ("آخر تحديث", "latest_chapter"),
    ("أحدث إضافة", "latest_webtoon"),
    ("الأكثر مشاهدة", "most_viewed"),
    ("الأعلى تقييماً", "top_rated"),
    ("الأكثر فصولاً", "most_chapters"),
    ("أبجدياً", "title"),
    ("عشوائي", "random"),
];

const CONTENT: &[(&str, &str)] = &[("الكل", ""), ("آمن", "safe"), ("للكبار +18", "adult")];
const TYPES: &[&str; 4] = &["comic", "manga", "manha", "manhwa"];
const STATUSES: &[&str; 3] = &["completed", "ongoing", "stopped"];

fn checkbox_group(name: &str, values: &[&str]) -> Filter {
    Filter::Group {
        name: name.to_owned(),
        filters: values
            .iter()
            .map(|value| Filter::CheckBox {
                name: (*value).to_owned(),
                default: false,
            })
            .collect(),
    }
}

#[must_use]
pub(crate) fn filter_list() -> Vec<Filter> {
    vec![
        Filter::Select {
            name: "الترتيب".to_owned(),
            values: SORTS.iter().map(|(label, _)| (*label).to_owned()).collect(),
            default: 2,
        },
        Filter::Select {
            name: "المحتوى".to_owned(),
            values: CONTENT
                .iter()
                .map(|(label, _)| (*label).to_owned())
                .collect(),
            default: 0,
        },
        checkbox_group("النوع", TYPES),
        checkbox_group("الحالة", STATUSES),
        Filter::Separator {
            name: String::new(),
        },
        Filter::Header {
            name: "اضغط على 'إعادة تعيين' لتحميل الفلاتر".to_owned(),
        },
    ]
}

fn apply_group(target: &mut [bool], change: &FilterChange) {
    let Some(inner) = change.group_change.as_deref() else {
        return;
    };
    if let Some(checked) = inner.check_box_state
        && let Ok(position) = usize::try_from(inner.position)
        && let Some(slot) = target.get_mut(position)
    {
        *slot = checked;
    }
}

#[must_use]
pub(crate) fn search_pairs(query: &str, changes: &[FilterChange]) -> Vec<(String, String)> {
    let mut sort = "most_viewed";
    let mut content = "";
    let mut types = vec![false; TYPES.len()];
    let mut statuses = vec![false; STATUSES.len()];
    for change in changes {
        let Ok(position) = usize::try_from(change.position) else {
            continue;
        };
        match position {
            0 => {
                if let Some(state) = change
                    .select_state
                    .and_then(|state| usize::try_from(state).ok())
                {
                    sort = SORTS.get(state).map_or("most_viewed", |(_, value)| *value);
                }
            }
            1 => {
                if let Some(state) = change
                    .select_state
                    .and_then(|state| usize::try_from(state).ok())
                {
                    content = CONTENT.get(state).map_or("", |(_, value)| *value);
                }
            }
            2 => apply_group(&mut types, change),
            3 => apply_group(&mut statuses, change),
            _ => {}
        }
    }

    let mut pairs = vec![("sort".to_owned(), sort.to_owned())];
    if !query.trim().is_empty() {
        pairs.push(("q".to_owned(), query.to_owned()));
    }
    for (index, checked) in types.iter().enumerate() {
        if *checked {
            pairs.push((
                "type[]".to_owned(),
                (*TYPES.get(index).unwrap_or(&TYPES[0])).to_owned(),
            ));
        }
    }
    for (index, checked) in statuses.iter().enumerate() {
        if *checked {
            pairs.push((
                "status[]".to_owned(),
                (*STATUSES.get(index).unwrap_or(&STATUSES[0])).to_owned(),
            ));
        }
    }
    if !content.is_empty() {
        pairs.push(("content".to_owned(), content.to_owned()));
    }
    pairs
}

#[cfg(test)]
mod tests {
    use super::*;

    fn select(position: i32, state: i32) -> FilterChange {
        FilterChange {
            position,
            select_state: Some(state),
            ..FilterChange::default()
        }
    }

    fn group(group: i32, item: i32, checked: bool) -> FilterChange {
        FilterChange {
            position: group,
            group_change: Some(Box::new(FilterChange {
                position: item,
                check_box_state: Some(checked),
                ..FilterChange::default()
            })),
            ..FilterChange::default()
        }
    }

    #[test]
    fn default_search_uses_the_most_viewed_sort() {
        assert_eq!(
            search_pairs("", &[]),
            vec![("sort".to_owned(), "most_viewed".to_owned())]
        );
    }

    #[test]
    fn query_and_filters_become_query_pairs() {
        let pairs = search_pairs(
            "love",
            &[
                select(0, 1),
                select(1, 2),
                group(2, 1, true),
                group(3, 2, true),
            ],
        );
        assert_eq!(
            pairs,
            vec![
                ("sort".to_owned(), "latest_webtoon".to_owned()),
                ("q".to_owned(), "love".to_owned()),
                ("type[]".to_owned(), "manga".to_owned()),
                ("status[]".to_owned(), "stopped".to_owned()),
                ("content".to_owned(), "adult".to_owned()),
            ]
        );
    }

    #[test]
    fn filter_list_matches_the_recorded_shape() {
        let list = filter_list();
        assert!(matches!(
            list.first().unwrap(),
            Filter::Select { default: 2, .. }
        ));
        assert!(
            matches!(list.get(2).unwrap(), Filter::Group { name, filters } if name == "النوع" && filters.len() == 4)
        );
        assert!(
            matches!(list.get(5).unwrap(), Filter::Header { name } if name.contains("إعادة تعيين"))
        );
    }
}
