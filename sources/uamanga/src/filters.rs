use ext_common::api::{Filter, FilterChange, TriState};

use crate::dto::CatalogData;

const FILTER_HINT: &str = "Натисніть «Скинути», щоб завантажити фільтри";

const SORT_OPTIONS: [(&str, &str); 6] = [
    ("За назвою", "title"),
    ("За переглядами", "popular"),
    ("Популярне зараз", "trending"),
    ("Нещодавно додані", "newest"),
    ("За рейтингом", "rating"),
    ("Нещодавно оновлені", "updated"),
];

const TYPE_OPTIONS: [(&str, &str); 4] = [
    ("Манґа", "manga"),
    ("Манхва", "manhwa"),
    ("Маньхва", "manhua"),
    ("OEL", "oel"),
];

const STATUS_OPTIONS: [(&str, &str); 4] = [
    ("Онґоїнґ", "ongoing"),
    ("Завершено", "completed"),
    ("Перерва", "hiatus"),
    ("Скасовано", "cancelled"),
];

const RATING_OPTIONS: [(&str, &str); 4] = [
    ("Загальне", "safe"),
    ("Спокусливе", "suggestive"),
    ("Еротичне", "erotica"),
    ("Доросле", "pornographic"),
];

#[derive(Clone, Copy)]
enum Slot {
    Sort,
    Genres,
    Tags,
    Type,
    Status,
    ContentRating,
}

pub(crate) struct AppliedFilters {
    pub(crate) sort: String,
    pub(crate) params: Vec<(String, String)>,
}

pub(crate) fn build_filters(data: Option<&CatalogData>) -> Vec<Filter> {
    let mut filters = vec![Filter::Select {
        name: "Сортувати".to_owned(),
        values: SORT_OPTIONS
            .iter()
            .map(|(label, _)| (*label).to_owned())
            .collect(),
        default: 1,
    }];
    if let Some(catalog) = data {
        if !catalog.genres.is_empty() {
            filters.push(tri_state_group(
                "Жанри",
                catalog.genres.iter().map(|e| e.name.as_str()),
            ));
        }
        if !catalog.tags.is_empty() {
            filters.push(tri_state_group(
                "Теги",
                catalog.tags.iter().map(|e| e.name.as_str()),
            ));
        }
    }
    filters.push(tri_state_group(
        "Тип",
        TYPE_OPTIONS.iter().map(|(label, _)| *label),
    ));
    filters.push(tri_state_group(
        "Статус",
        STATUS_OPTIONS.iter().map(|(label, _)| *label),
    ));
    filters.push(Filter::Group {
        name: "Рейтинг вмісту".to_owned(),
        filters: RATING_OPTIONS
            .iter()
            .map(|(label, _)| Filter::CheckBox {
                name: (*label).to_owned(),
                default: false,
            })
            .collect(),
    });
    if data.is_none() {
        filters.push(Filter::Separator {
            name: String::new(),
        });
        filters.push(Filter::Header {
            name: FILTER_HINT.to_owned(),
        });
    }
    filters
}

fn tri_state_group<'a>(name: &str, labels: impl Iterator<Item = &'a str>) -> Filter {
    Filter::Group {
        name: name.to_owned(),
        filters: labels
            .map(|label| Filter::TriState {
                name: label.to_owned(),
                default: TriState::Ignore,
            })
            .collect(),
    }
}

fn slot_layout(data: Option<&CatalogData>) -> Vec<Slot> {
    let mut slots = vec![Slot::Sort];
    if let Some(catalog) = data {
        if !catalog.genres.is_empty() {
            slots.push(Slot::Genres);
        }
        if !catalog.tags.is_empty() {
            slots.push(Slot::Tags);
        }
    }
    slots.extend([Slot::Type, Slot::Status, Slot::ContentRating]);
    slots
}

pub(crate) fn apply_filters(
    default_sort: &str,
    changes: &[FilterChange],
    data: Option<&CatalogData>,
) -> AppliedFilters {
    let layout = slot_layout(data);
    let mut sort = default_sort.to_owned();
    let mut params = Vec::new();
    for change in changes {
        let Ok(position) = usize::try_from(change.position) else {
            continue;
        };
        let Some(&slot) = layout.get(position) else {
            continue;
        };
        match slot {
            Slot::Sort => {
                if let Some(idx) = change.select_state
                    && let Ok(index) = usize::try_from(idx)
                    && let Some(&(_, value)) = SORT_OPTIONS.get(index)
                {
                    value.clone_into(&mut sort);
                }
            }
            Slot::Genres => {
                if let Some(catalog) = data {
                    push_tri_state(
                        &mut params,
                        change,
                        "genre",
                        "exclude_genre",
                        &catalog.genres,
                        |e| e.slug.as_str(),
                    );
                }
            }
            Slot::Tags => {
                if let Some(catalog) = data {
                    push_tri_state(
                        &mut params,
                        change,
                        "tag",
                        "exclude_tag",
                        &catalog.tags,
                        |e| e.slug.as_str(),
                    );
                }
            }
            Slot::Type => push_tri_state(
                &mut params,
                change,
                "type",
                "exclude_type",
                &TYPE_OPTIONS,
                |(_, v)| v,
            ),
            Slot::Status => push_tri_state(
                &mut params,
                change,
                "status",
                "exclude_status",
                &STATUS_OPTIONS,
                |(_, v)| v,
            ),
            Slot::ContentRating => {
                if let Some(child) = change.group_change.as_deref()
                    && let Ok(pos) = usize::try_from(child.position)
                    && child.check_box_state == Some(true)
                    && let Some(&(_, value)) = RATING_OPTIONS.get(pos)
                {
                    params.push(("content_rating".to_owned(), value.to_owned()));
                }
            }
        }
    }
    AppliedFilters { sort, params }
}

fn push_tri_state<T>(
    params: &mut Vec<(String, String)>,
    change: &FilterChange,
    include_key: &str,
    exclude_key: &str,
    options: &[T],
    value_of: impl Fn(&T) -> &str,
) {
    let Some(child) = change.group_change.as_deref() else {
        return;
    };
    let Ok(pos) = usize::try_from(child.position) else {
        return;
    };
    let Some(item) = options.get(pos) else {
        return;
    };
    match child.tri_state {
        Some(TriState::Include) => {
            params.push((include_key.to_owned(), value_of(item).to_owned()));
        }
        Some(TriState::Exclude) => {
            params.push((exclude_key.to_owned(), value_of(item).to_owned()));
        }
        _ => {}
    }
}
