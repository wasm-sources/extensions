use ext_common::api::{Filter, FilterChange, SortSelection, TriState};

use crate::dto::{COUNTRIES, CatalogueInput, FORMATS};

pub(crate) const FILTER_FETCH_HINT_RU: &str = "Нажмите «Сбросить», чтобы загрузить фильтры";

const SORTS: &[(&str, &str)] = &[
    ("Просмотрам", "viewsCount"),
    ("Лайкам", "likesCount"),
    ("Главам", "chaptersCount"),
    ("Закладкам", "bookmarksCount"),
    ("Рейтингу", "averageRating"),
    ("Дате создания", "createdAt"),
    ("Дате последней главы", "latestChapterAt"),
];

const STATUSES: &[(&str, &str)] = &[
    ("Анонс", "ANNOUNCE"),
    ("Онгоинг", "ONGOING"),
    ("Завершен", "DONE"),
    ("Заморожен", "FROZEN"),
];

const CONTENT_STATUSES: &[(&str, &str)] = &[
    ("Безопасный", "SAFE"),
    ("Неприемлемый", "UNSAFE"),
    ("Эротика", "EROTIC"),
    ("Порнография", "PORNOGRAPHIC"),
];

#[derive(Clone, Debug, Default)]
pub(crate) struct FilterLabels {
    pub genres: Vec<(String, String)>,
    pub tags: Vec<(String, String)>,
}

struct FilterLayout {
    genres: Option<i32>,
    tags: Option<i32>,
    strict: Option<i32>,
    status: i32,
    format: i32,
    country: i32,
    content_status: i32,
    rating: i32,
    year: i32,
    chapters: i32,
}

impl FilterLayout {
    fn for_labels(labels: Option<&FilterLabels>) -> Self {
        let mut pos = 1i32;
        let mut genres = None;
        let mut tags = None;
        let mut strict = None;
        if let Some(data) = labels {
            if !data.genres.is_empty() {
                genres = Some(pos);
                pos += 1;
            }
            if !data.tags.is_empty() {
                tags = Some(pos);
                pos += 1;
            }
            strict = Some(pos);
            pos += 1;
        }
        Self {
            genres,
            tags,
            strict,
            status: pos,
            format: pos + 1,
            country: pos + 2,
            content_status: pos + 3,
            rating: pos + 4,
            year: pos + 5,
            chapters: pos + 6,
        }
    }
}

pub(crate) fn build_filters(labels: Option<&FilterLabels>) -> Vec<Filter> {
    let mut list = vec![Filter::Sort {
        name: "Сортировать по".to_owned(),
        values: SORTS.iter().map(|(name, _)| (*name).to_owned()).collect(),
        default: Some(SortSelection {
            index: 0,
            ascending: false,
        }),
    }];
    if let Some(data) = labels {
        if !data.genres.is_empty() {
            list.push(label_group("Жанры", &data.genres));
        }
        if !data.tags.is_empty() {
            list.push(label_group("Теги", &data.tags));
        }
        list.push(Filter::CheckBox {
            name: "Строгое совпадение жанров и тегов".to_owned(),
            default: false,
        });
    }
    list.push(checkbox_group("Статус", STATUSES));
    list.push(checkbox_group_reversed("Формат", FORMATS));
    list.push(checkbox_group_reversed("Страна", COUNTRIES));
    list.push(checkbox_group("Возрастной рейтинг", CONTENT_STATUSES));
    list.push(range_group("Рейтинг"));
    list.push(range_group("Год выпуска"));
    list.push(range_group("Количество глав"));
    if labels.is_none() {
        list.push(Filter::Separator {
            name: String::new(),
        });
        list.push(Filter::Header {
            name: FILTER_FETCH_HINT_RU.to_owned(),
        });
    }
    list
}

fn label_group(name: &str, labels: &[(String, String)]) -> Filter {
    Filter::Group {
        name: name.to_owned(),
        filters: labels
            .iter()
            .map(|(label, _)| Filter::TriState {
                name: label.clone(),
                default: TriState::Ignore,
            })
            .collect(),
    }
}

fn checkbox_group(name: &str, options: &[(&str, &str)]) -> Filter {
    Filter::Group {
        name: name.to_owned(),
        filters: options
            .iter()
            .map(|(label, _)| Filter::CheckBox {
                name: (*label).to_owned(),
                default: false,
            })
            .collect(),
    }
}

fn checkbox_group_reversed(name: &str, options: &[(&str, &str)]) -> Filter {
    Filter::Group {
        name: name.to_owned(),
        filters: options
            .iter()
            .map(|(_, label)| Filter::CheckBox {
                name: (*label).to_owned(),
                default: false,
            })
            .collect(),
    }
}

fn range_group(name: &str) -> Filter {
    Filter::Group {
        name: name.to_owned(),
        filters: vec![
            Filter::Text {
                name: "От".to_owned(),
                default: String::new(),
            },
            Filter::Text {
                name: "До".to_owned(),
                default: String::new(),
            },
        ],
    }
}

pub(crate) fn apply_filters(
    input: &mut CatalogueInput,
    changes: &[FilterChange],
    labels: Option<&FilterLabels>,
) {
    let layout = FilterLayout::for_labels(labels);
    let sort = changes
        .iter()
        .rev()
        .find(|c| c.position == 0)
        .and_then(|c| c.sort_state);
    let (sort_key, order) = match sort {
        Some(sel) => {
            let idx = usize::try_from(sel.index).unwrap_or(0);
            let key = SORTS.get(idx).map_or("viewsCount", |(_, v)| *v);
            let ord = if sel.ascending { "asc" } else { "desc" };
            (key, ord)
        }
        None => ("viewsCount", "desc"),
    };
    input.sort = Some(sort_key.to_owned());
    input.order_by = Some(order.to_owned());

    let mut include = Vec::new();
    let mut exclude = Vec::new();
    if let Some(data) = labels {
        if let Some(pos) = layout.genres {
            collect_tristate(changes, pos, &data.genres, &mut include, &mut exclude);
        }
        if let Some(pos) = layout.tags {
            collect_tristate(changes, pos, &data.tags, &mut include, &mut exclude);
        }
    }
    if !include.is_empty() {
        input.labels_include = Some(include);
    }
    if !exclude.is_empty() {
        input.labels_exclude = Some(exclude);
    }
    if let Some(pos) = layout.strict {
        let strict = changes
            .iter()
            .rev()
            .find(|c| c.position == pos)
            .and_then(|c| c.check_box_state)
            .unwrap_or(false);
        if strict {
            input.strict_label_equal = Some(true);
        }
    }

    input.status = collect_checkboxes(changes, layout.status, STATUSES, false);
    input.formats = collect_checkboxes(changes, layout.format, FORMATS, true);
    input.country = collect_checkboxes(changes, layout.country, COUNTRIES, true);
    input.content_status =
        collect_checkboxes(changes, layout.content_status, CONTENT_STATUSES, false);
    (input.average_rating_min, input.average_rating_max) = collect_range(changes, layout.rating);
    (input.year_min, input.year_max) = collect_range(changes, layout.year);
    (input.chapters_count_min, input.chapters_count_max) = collect_range(changes, layout.chapters);
}

fn collect_tristate(
    changes: &[FilterChange],
    position: i32,
    options: &[(String, String)],
    include: &mut Vec<String>,
    exclude: &mut Vec<String>,
) {
    let mut states = vec![TriState::Ignore; options.len()];
    for change in changes.iter().filter(|c| c.position == position) {
        if let Some(inner) = change.group_change.as_deref()
            && let Some(val) = inner.tri_state
            && let Ok(idx) = usize::try_from(inner.position)
            && let Some(slot) = states.get_mut(idx)
        {
            *slot = val;
        }
    }
    for ((_, id), state) in options.iter().zip(states) {
        match state {
            TriState::Include => include.push(id.clone()),
            TriState::Exclude => exclude.push(id.clone()),
            TriState::Ignore => {}
        }
    }
}

fn collect_checkboxes(
    changes: &[FilterChange],
    position: i32,
    options: &[(&str, &str)],
    value_first: bool,
) -> Option<Vec<String>> {
    let mut states = vec![false; options.len()];
    for change in changes.iter().filter(|c| c.position == position) {
        if let Some(inner) = change.group_change.as_deref()
            && let Some(val) = inner.check_box_state
            && let Ok(idx) = usize::try_from(inner.position)
            && let Some(slot) = states.get_mut(idx)
        {
            *slot = val;
        }
    }
    let selected: Vec<String> = options
        .iter()
        .zip(states)
        .filter(|(_, checked)| *checked)
        .map(|((a, b), _)| if value_first { *a } else { *b }.to_owned())
        .collect();
    (!selected.is_empty()).then_some(selected)
}

fn collect_range(changes: &[FilterChange], position: i32) -> (Option<i64>, Option<i64>) {
    let mut min_text = None;
    let mut max_text = None;
    for change in changes.iter().filter(|c| c.position == position) {
        if let Some(inner) = change.group_change.as_deref()
            && let Some(text) = inner.text_state.as_deref()
        {
            match inner.position {
                0 => min_text = Some(text),
                1 => max_text = Some(text),
                _ => {}
            }
        }
    }
    (
        min_text.and_then(|s| s.trim().parse::<i64>().ok()),
        max_text.and_then(|s| s.trim().parse::<i64>().ok()),
    )
}
