use ext_common::api::{Filter, FilterChange, SortSelection, TriState};

use crate::dto::{LabelDto, capitalize_first};
use crate::queries::{ExcludeInclude, OrderByDto, SearchTachiyomiMangaVariables};

const ORDER_FIELDS: [&str; 2] = ["SCORE", "POPULARITY_SCORE"];

const TYPES: [(&str, &str); 6] = [
    ("Манга", "MANGA"),
    ("Манхва", "MANHWA"),
    ("Маньхуа", "MANHUA"),
    ("Комикс", "COMICS"),
    ("OEL Манга", "OEL_MANGA"),
    ("РуМанга", "RU_MANGA"),
];

const FORMATS: [(&str, &str); 8] = [
    ("Сборник", "DIGEST"),
    ("Додзинси", "DOUJINSHI"),
    ("В цвете", "IN_COLOR"),
    ("Сингл", "SINGLE"),
    ("Веб", "WEB"),
    ("Вебтун", "WEBTOON"),
    ("Ёнкома", "YONKOMA"),
    ("Short", "SHORT"),
];

const STATUSES: [(&str, &str); 5] = [
    ("Анонс", "ANNOUNCE"),
    ("Онгоинг", "ONGOING"),
    ("Выпущено", "FINISHED"),
    ("Приостановлено", "HIATUS"),
    ("Отменено", "CANCELLED"),
];

const TRANSLATION_STATUSES: [(&str, &str); 4] = [
    ("Переводится", "IN_PROGRESS"),
    ("Завершён", "FINISHED"),
    ("Заморожен", "FROZEN"),
    ("Заброшен", "ABANDONED"),
];

const AGES: [(&str, &str); 4] = [
    ("0+", "GENERAL"),
    ("12+", "SENSITIVE"),
    ("16+", "QUESTIONABLE"),
    ("18+", "EXPLICIT"),
];

const LABEL_GROUPS: [(&str, &str); 5] = [
    ("Темы", "TEFCRUw6NQ"),
    ("Сеттинг", "TEFCRUw6NA"),
    ("Элементы", "TEFCRUw6Ng"),
    ("Черты", "TEFCRUw6Mw"),
    ("Демография", "TEFCRUw6Nw"),
];

#[derive(Clone, Debug)]
pub(crate) struct LabelFilter {
    pub name: String,
    pub slug: String,
    pub root_id: String,
}

#[must_use]
pub(crate) fn labels_from_dto(labels: Vec<LabelDto>) -> Vec<LabelFilter> {
    let mut out: Vec<LabelFilter> = labels
        .into_iter()
        .map(|label| {
            let name = label
                .titles
                .iter()
                .find(|title| title.lang == "RU")
                .map_or_else(
                    || label.slug.clone(),
                    |title| capitalize_first(&title.content),
                );
            LabelFilter {
                name,
                slug: label.slug,
                root_id: label.root_id.unwrap_or_default(),
            }
        })
        .collect();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

#[must_use]
pub(crate) fn filter_fetch_hint(lang: &str) -> &'static str {
    match lang {
        "ru" => "Нажмите «Сбросить», чтобы загрузить фильтры",
        _ => "Tap 'Reset' to load filters",
    }
}

#[must_use]
pub(crate) fn mirror_title(lang: &str) -> &'static str {
    match lang {
        "ru" => "Домен",
        _ => "Preferred Mirror",
    }
}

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

#[must_use]
pub(crate) fn build_filter_list(lang: &str, labels: Option<&[LabelFilter]>) -> Vec<Filter> {
    let mut filters = vec![
        Filter::Sort {
            name: "Сортировка".to_owned(),
            values: vec!["По рейтингу".to_owned(), "По популярности".to_owned()],
            default: Some(SortSelection {
                index: 1,
                ascending: false,
            }),
        },
        tri_group("Тип", &TYPES),
        tri_group("Формат", &FORMATS),
        tri_group("Статус", &STATUSES),
        tri_group("Статус перевода", &TRANSLATION_STATUSES),
        tri_group("Возрастное ограничение", &AGES),
    ];

    match labels {
        None => {
            filters.push(Filter::Separator {
                name: String::new(),
            });
            filters.push(Filter::Header {
                name: filter_fetch_hint(lang).to_owned(),
            });
        }
        Some(list) if !list.is_empty() => {
            for (group_name, root_id) in LABEL_GROUPS {
                let group_filters = list
                    .iter()
                    .filter(|label| label.root_id == root_id)
                    .map(|label| Filter::TriState {
                        name: label.name.clone(),
                        default: TriState::Ignore,
                    })
                    .collect();
                filters.push(Filter::Group {
                    name: group_name.to_owned(),
                    filters: group_filters,
                });
            }
        }
        Some(_) => {}
    }

    filters
}

fn apply_tri_change(states: &mut [TriState], change: &FilterChange) {
    if let Some(inner) = change.group_change.as_deref()
        && let Some(state) = inner.tri_state
        && let Ok(index) = usize::try_from(inner.position)
        && let Some(slot) = states.get_mut(index)
    {
        *slot = state;
    }
}

fn collect_static_exclude_include(
    items: &[(&str, &str)],
    states: &[TriState],
) -> Option<ExcludeInclude> {
    let mut include = Vec::new();
    let mut exclude = Vec::new();
    for ((_, slug), &state) in items.iter().zip(states) {
        match state {
            TriState::Include => include.push((*slug).to_owned()),
            TriState::Exclude => exclude.push((*slug).to_owned()),
            TriState::Ignore => {}
        }
    }
    ExcludeInclude { include, exclude }.into_non_empty()
}

#[must_use]
pub(crate) fn apply_filters(
    changes: &[FilterChange],
    labels: Option<&[LabelFilter]>,
    query: &str,
    offset: i32,
) -> SearchTachiyomiMangaVariables {
    let mut order_field = "POPULARITY_SCORE";
    let mut order_direction = "DESC";
    let mut type_states = [TriState::Ignore; TYPES.len()];
    let mut format_states = [TriState::Ignore; FORMATS.len()];
    let mut status_states = [TriState::Ignore; STATUSES.len()];
    let mut tstatus_states = [TriState::Ignore; TRANSLATION_STATUSES.len()];
    let mut age_states = [TriState::Ignore; AGES.len()];

    let label_groups: Vec<Vec<&LabelFilter>> = match labels {
        Some(list) if !list.is_empty() => LABEL_GROUPS
            .iter()
            .map(|(_, root_id)| {
                list.iter()
                    .filter(|label| label.root_id == *root_id)
                    .collect()
            })
            .collect(),
        _ => Vec::new(),
    };
    let mut label_states: Vec<Vec<TriState>> = label_groups
        .iter()
        .map(|group| vec![TriState::Ignore; group.len()])
        .collect();

    for change in changes {
        match change.position {
            0 => {
                if let Some(sort) = &change.sort_state {
                    let index = usize::try_from(sort.index).unwrap_or(1);
                    order_field = ORDER_FIELDS
                        .get(index)
                        .copied()
                        .unwrap_or("POPULARITY_SCORE");
                    order_direction = if sort.ascending { "ASC" } else { "DESC" };
                }
            }
            1 => apply_tri_change(&mut type_states, change),
            2 => apply_tri_change(&mut format_states, change),
            3 => apply_tri_change(&mut status_states, change),
            4 => apply_tri_change(&mut tstatus_states, change),
            5 => apply_tri_change(&mut age_states, change),
            pos @ 6..=10 => {
                if let Ok(group_idx) = usize::try_from(pos - 6)
                    && let Some(states) = label_states.get_mut(group_idx)
                {
                    apply_tri_change(states, change);
                }
            }
            _ => {}
        }
    }

    let mut include_genres = Vec::new();
    let mut exclude_genres = Vec::new();
    for (group, states) in label_groups.iter().zip(&label_states) {
        for (label, &state) in group.iter().zip(states) {
            match state {
                TriState::Include => include_genres.push(label.slug.clone()),
                TriState::Exclude => exclude_genres.push(label.slug.clone()),
                TriState::Ignore => {}
            }
        }
    }

    SearchTachiyomiMangaVariables {
        query: (!query.is_empty()).then(|| query.to_owned()),
        manga_type: collect_static_exclude_include(&TYPES, &type_states),
        status: collect_static_exclude_include(&STATUSES, &status_states),
        rating: collect_static_exclude_include(&AGES, &age_states),
        format: collect_static_exclude_include(&FORMATS, &format_states),
        translation_status: collect_static_exclude_include(&TRANSLATION_STATUSES, &tstatus_states),
        label: ExcludeInclude {
            include: include_genres,
            exclude: exclude_genres,
        }
        .into_non_empty(),
        order_by: Some(OrderByDto {
            direction: order_direction,
            field: order_field,
        }),
        offset: Some(offset),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dto::TitleDto;

    #[test]
    fn filter_list_without_cache_appends_separator_and_ru_hint() {
        let filters = build_filter_list("ru", None);
        assert_eq!(filters.len(), 8);
        assert!(matches!(filters.get(6).unwrap(), Filter::Separator { name } if name.is_empty()));
        assert!(matches!(
            filters.get(7).unwrap(),
            Filter::Header { name } if name == "Нажмите «Сбросить», чтобы загрузить фильтры"
        ));
    }

    #[test]
    fn filter_list_with_labels_groups_and_sorts_them() {
        let labels = labels_from_dto(vec![
            LabelDto {
                root_id: Some("TEFCRUw6NQ".to_owned()),
                slug: "drama".to_owned(),
                titles: vec![TitleDto {
                    lang: "RU".to_owned(),
                    content: "драма".to_owned(),
                }],
            },
            LabelDto {
                root_id: Some("TEFCRUw6NQ".to_owned()),
                slug: "action".to_owned(),
                titles: vec![TitleDto {
                    lang: "RU".to_owned(),
                    content: "боевик".to_owned(),
                }],
            },
        ]);
        let filters = build_filter_list("ru", Some(&labels));
        assert_eq!(filters.len(), 11);
        match filters.get(6).unwrap() {
            Filter::Group { name, filters } => {
                assert_eq!(name, "Темы");
                assert_eq!(filters.len(), 2);
                assert!(
                    matches!(filters.first().unwrap(), Filter::TriState { name, .. } if name == "Боевик")
                );
                assert!(
                    matches!(filters.get(1).unwrap(), Filter::TriState { name, .. } if name == "Драма")
                );
            }
            other @ (Filter::Header { .. }
            | Filter::Separator { .. }
            | Filter::Select { .. }
            | Filter::Text { .. }
            | Filter::CheckBox { .. }
            | Filter::TriState { .. }
            | Filter::Sort { .. }) => panic!("expected group, got {other:?}"),
        }
    }

    #[test]
    fn apply_filters_maps_sort_and_tri_states() {
        let changes = vec![
            FilterChange {
                position: 0,
                sort_state: Some(SortSelection {
                    index: 0,
                    ascending: true,
                }),
                ..FilterChange::default()
            },
            FilterChange {
                position: 1,
                group_change: Some(Box::new(FilterChange {
                    position: 0,
                    tri_state: Some(TriState::Include),
                    ..FilterChange::default()
                })),
                ..FilterChange::default()
            },
            FilterChange {
                position: 5,
                group_change: Some(Box::new(FilterChange {
                    position: 3,
                    tri_state: Some(TriState::Exclude),
                    ..FilterChange::default()
                })),
                ..FilterChange::default()
            },
        ];

        let vars = apply_filters(&changes, None, "love", 10);
        assert_eq!(vars.query.as_deref(), Some("love"));
        assert_eq!(
            vars.order_by,
            Some(OrderByDto {
                direction: "ASC",
                field: "SCORE",
            })
        );
        assert_eq!(
            vars.manga_type,
            Some(ExcludeInclude {
                include: vec!["MANGA".to_owned()],
                exclude: Vec::new(),
            })
        );
        assert_eq!(
            vars.rating,
            Some(ExcludeInclude {
                include: Vec::new(),
                exclude: vec!["EXPLICIT".to_owned()],
            })
        );
        assert_eq!(vars.offset, Some(10));
    }
}
