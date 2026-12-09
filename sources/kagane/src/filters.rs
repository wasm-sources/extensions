use std::collections::{HashMap, HashSet};

use ext_common::api::{Filter, FilterChange, SortSelection, SourceError, TriState};
use serde::ser::SerializeMap;
use serde::{Serialize, Serializer};
use serde_json::{Map, Value};

pub struct OrderedObject(pub Vec<(String, Value)>);

impl OrderedObject {
    pub fn new() -> Self {
        Self(Vec::new())
    }

    pub fn insert(&mut self, key: &str, value: Value) {
        self.0.push((key.to_owned(), value));
    }
}

impl Serialize for OrderedObject {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(self.0.len()))?;
        for (k, v) in &self.0 {
            map.serialize_entry(k, v)?;
        }
        map.end()
    }
}

use crate::dto::MetadataDto;
use crate::prefs::{CONTENT_RATING_LABELS, CONTENT_RATINGS, FORMAT_OPTIONS, Prefs};

pub const SORT_OPTIONS: [(&str, &str); 9] = [
    ("Relevance", ""),
    ("Popular (Total Views)", "total_views"),
    ("Popular (Average Views)", "avg_views"),
    ("Popular (Today)", "avg_views_today"),
    ("Popular (Week)", "avg_views_week"),
    ("Popular (Month)", "avg_views_month"),
    ("Latest", "updated_at"),
    ("Books count", "current_books"),
    ("Created at", "created_at"),
];

const STATUS_OPTIONS: [(&str, &str); 4] = [
    ("Ongoing", "Ongoing"),
    ("Completed", "Completed"),
    ("Hiatus", "Hiatus"),
    ("Cancelled", "Abandoned"),
];

const MAX_SOURCE_FILTER: usize = 50;

pub fn build_filter_list(lang: &str, prefs: &Prefs, meta: Option<&MetadataDto>) -> Vec<Filter> {
    let default_ratings: HashSet<&str> = prefs.content_ratings().into_iter().collect();
    let mut filters = vec![
        Filter::Sort {
            name: "Sort By".to_owned(),
            values: SORT_OPTIONS.iter().map(|(n, _)| (*n).to_owned()).collect(),
            default: Some(SortSelection {
                index: 0,
                ascending: false,
            }),
        },
        Filter::Group {
            name: "Content Rating".to_owned(),
            filters: CONTENT_RATINGS
                .iter()
                .zip(CONTENT_RATING_LABELS)
                .map(|(id, label)| Filter::CheckBox {
                    name: label.to_owned(),
                    default: default_ratings.contains(id),
                })
                .collect(),
        },
        Filter::Group {
            name: "Format".to_owned(),
            filters: FORMAT_OPTIONS
                .iter()
                .map(|&name| Filter::CheckBox {
                    name: name.to_owned(),
                    default: !prefs.excluded_formats.is_empty()
                        && !prefs.excluded_formats.contains(name),
                })
                .collect(),
        },
        Filter::Group {
            name: "Status".to_owned(),
            filters: STATUS_OPTIONS
                .iter()
                .map(|(name, _)| Filter::CheckBox {
                    name: (*name).to_owned(),
                    default: false,
                })
                .collect(),
        },
        Filter::Separator {
            name: String::new(),
        },
    ];

    if let Some(meta) = meta {
        push_meta_filters(&mut filters, prefs, meta);
    }

    filters.extend([
        Filter::Text {
            name: "Year (e.g. 2024, 2024-2026, or 2024+)".to_owned(),
            default: String::new(),
        },
        Filter::Text {
            name: "Chapters (e.g. 1-20, 21-100, 101+)".to_owned(),
            default: String::new(),
        },
        Filter::Text {
            name: "Person (e.g. ONE, -Kokou no Hashiguchi)".to_owned(),
            default: String::new(),
        },
        Filter::Text {
            name: "Group (e.g. Asura Scans, -The Hours Between)".to_owned(),
            default: String::new(),
        },
    ]);

    if meta.is_none() {
        filters.push(Filter::Separator {
            name: String::new(),
        });
        filters.push(Filter::Header {
            name: reset_filters_header(lang).to_owned(),
        });
    }

    filters
}

fn reset_filters_header(lang: &str) -> &'static str {
    match lang {
        "ja" => "「リセット」をタップしてフィルターを読み込む",
        "es" | "es-419" => "Pulse 'Restablecer' para cargar los filtros",
        "de" => "Tippe auf „Zurücksetzen“, um die Filter zu laden",
        "pt-BR" => "Toque em 'Redefinir' para carregar os filtros",
        "ru" => "Нажмите «Сбросить», чтобы загрузить фильтры",
        "ar" => "اضغط على 'إعادة تعيين' لتحميل الفلاتر",
        _ => "Tap 'Reset' to load filters",
    }
}

fn push_meta_filters(filters: &mut Vec<Filter>, prefs: &Prefs, meta: &MetadataDto) {
    let genres = meta.sorted_genres();
    let sources = meta.sorted_sources(&prefs.source_display_mode);
    filters.push(Filter::Group {
        name: "Genres".to_owned(),
        filters: genres
            .into_iter()
            .map(|(_, name)| Filter::TriState {
                name,
                default: TriState::Ignore,
            })
            .collect(),
    });
    filters.push(Filter::CheckBox {
        name: "Match all selected genres".to_owned(),
        default: true,
    });
    filters.push(Filter::Text {
        name: "Tags (e.g. Medieval, -Politics)".to_owned(),
        default: String::new(),
    });
    filters.push(Filter::CheckBox {
        name: "Match all selected tags".to_owned(),
        default: true,
    });
    filters.push(Filter::Group {
        name: "Sources".to_owned(),
        filters: sources
            .into_iter()
            .map(|(_, name)| Filter::CheckBox {
                name,
                default: false,
            })
            .collect(),
    });
    filters.push(Filter::Separator {
        name: String::new(),
    });
}

pub struct SearchParams {
    pub body: OrderedObject,
    pub sort_param: String,
    pub staff_query: String,
    pub group_query: String,
}

struct FilterState {
    sort_sel: (usize, bool),
    rating_checked: Vec<bool>,
    format_checked: Vec<bool>,
    status_checked: Vec<bool>,
    genre_states: Vec<TriState>,
    genres_match_all: bool,
    tags_text: String,
    tags_match_all: bool,
    source_checked: Vec<bool>,
    year_text: String,
    chapter_text: String,
    staff_query: String,
    group_query: String,
}

impl FilterState {
    fn new(
        prefs: &Prefs,
        genres_len: usize,
        sources_len: usize,
        default_sort: Option<(usize, bool)>,
    ) -> Self {
        let default_ratings: HashSet<&str> = prefs.content_ratings().into_iter().collect();
        Self {
            sort_sel: default_sort.unwrap_or((0, false)),
            rating_checked: CONTENT_RATINGS
                .iter()
                .map(|id| default_ratings.contains(id))
                .collect(),
            format_checked: FORMAT_OPTIONS
                .iter()
                .map(|&name| {
                    !prefs.excluded_formats.is_empty() && !prefs.excluded_formats.contains(name)
                })
                .collect(),
            status_checked: vec![false; STATUS_OPTIONS.len()],
            genre_states: vec![TriState::Ignore; genres_len],
            genres_match_all: true,
            tags_text: String::new(),
            tags_match_all: true,
            source_checked: vec![false; sources_len],
            year_text: String::new(),
            chapter_text: String::new(),
            staff_query: String::new(),
            group_query: String::new(),
        }
    }

    fn apply(&mut self, change: &FilterChange, has_meta: bool, offset: i32) {
        match change.position {
            0 => {
                if let Some(sel) = &change.sort_state {
                    self.sort_sel = (usize::try_from(sel.index).unwrap_or(0), sel.ascending);
                }
            }
            1 => apply_group_bool(change, &mut self.rating_checked),
            2 => apply_group_bool(change, &mut self.format_checked),
            3 => apply_group_bool(change, &mut self.status_checked),
            5 if has_meta => apply_group_tri(change, &mut self.genre_states),
            6 if has_meta => {
                if let Some(v) = change.check_box_state {
                    self.genres_match_all = v;
                }
            }
            7 if has_meta => {
                if let Some(v) = &change.text_state {
                    self.tags_text.clone_from(v);
                }
            }
            8 if has_meta => {
                if let Some(v) = change.check_box_state {
                    self.tags_match_all = v;
                }
            }
            9 if has_meta => apply_group_bool(change, &mut self.source_checked),
            p if p == offset => {
                if let Some(v) = &change.text_state {
                    self.year_text.clone_from(v);
                }
            }
            p if p == offset + 1 => {
                if let Some(v) = &change.text_state {
                    self.chapter_text.clone_from(v);
                }
            }
            p if p == offset + 2 => {
                if let Some(v) = &change.text_state {
                    self.staff_query.clone_from(v);
                }
            }
            p if p == offset + 3 => {
                if let Some(v) = &change.text_state {
                    self.group_query.clone_from(v);
                }
            }
            _ => {}
        }
    }
}

fn apply_group_bool(change: &FilterChange, slots: &mut [bool]) {
    if let Some(inner) = &change.group_change
        && let Ok(idx) = usize::try_from(inner.position)
        && let (Some(slot), Some(val)) = (slots.get_mut(idx), inner.check_box_state)
    {
        *slot = val;
    }
}

fn apply_group_tri(change: &FilterChange, slots: &mut [TriState]) {
    if let Some(inner) = &change.group_change
        && let Ok(idx) = usize::try_from(inner.position)
        && let (Some(slot), Some(val)) = (slots.get_mut(idx), inner.tri_state)
    {
        *slot = val;
    }
}

fn age_rating_api(id: &str) -> &'static str {
    match id {
        "fifteenplus" => "FifteenPlus",
        "eighteenplus" => "EighteenPlus",
        _ => "Safe",
    }
}

fn parse_range(input: &str) -> Option<(Option<i64>, Option<i64>)> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return None;
    }
    let (min_text, max_text) = if let Some(prefix) = trimmed.strip_suffix('+') {
        (prefix, None)
    } else if let Some((a, b)) = trimmed.split_once('-') {
        (a, Some(b))
    } else {
        (trimmed, None)
    };
    let min = min_text.trim().parse::<i64>().ok();
    let max = max_text.and_then(|s| s.trim().parse::<i64>().ok());
    if min.is_none() && max.is_none() {
        None
    } else {
        Some((min, max))
    }
}

fn put_range(body: &mut OrderedObject, key: &str, input: &str) {
    if let Some((min, max)) = parse_range(input) {
        let mut obj = Map::new();
        if let Some(v) = min {
            obj.insert("min".to_owned(), Value::from(v));
        }
        if let Some(v) = max {
            obj.insert("max".to_owned(), Value::from(v));
        }
        body.insert(key, Value::Object(obj));
    }
}

pub fn build_search_params(
    lang: &str,
    query: &str,
    changes: &[FilterChange],
    prefs: &Prefs,
    meta: Option<&MetadataDto>,
    default_sort: Option<(usize, bool)>,
) -> Result<SearchParams, SourceError> {
    let genres_list = meta.map_or_default(MetadataDto::sorted_genres);
    let sources_list = meta.map_or_default(|m| m.sorted_sources(&prefs.source_display_mode));
    let mut state = FilterState::new(prefs, genres_list.len(), sources_list.len(), default_sort);
    let offset = if meta.is_some() { 11 } else { 5 };
    for change in changes {
        state.apply(change, meta.is_some(), offset);
    }

    let mut body = OrderedObject::new();
    if !query.trim().is_empty() {
        body.insert("title", Value::from(query));
    }
    let source_types = if prefs.source_display_mode == "official" {
        vec![Value::from("Official")]
    } else {
        vec![
            Value::from("Official"),
            Value::from("Unofficial"),
            Value::from("Mixed"),
        ]
    };
    body.insert("source_type", Value::Array(source_types));

    insert_ratings_and_facets(&mut body, prefs, &state);
    insert_genres(
        &mut body,
        &genres_list,
        &state.genre_states,
        &prefs.excluded_genre_ids,
        state.genres_match_all,
    );
    if let Some(meta) = meta {
        insert_tags(
            &mut body,
            &state.tags_text,
            &meta.tags,
            state.tags_match_all,
        );
    }
    insert_sources(&mut body, &sources_list, &state.source_checked)?;
    put_range(&mut body, "start_year", &state.year_text);
    put_range(&mut body, "current_books", &state.chapter_text);
    body.insert("content_lang", Value::Array(vec![Value::from(lang)]));

    let base_sort = SORT_OPTIONS.get(state.sort_sel.0).map_or("", |(_, v)| *v);
    let sort_param = if base_sort.is_empty() {
        String::new()
    } else if state.sort_sel.1 {
        format!("{base_sort},asc")
    } else {
        format!("{base_sort},desc")
    };

    Ok(SearchParams {
        body,
        sort_param,
        staff_query: state.staff_query,
        group_query: state.group_query,
    })
}

fn insert_ratings_and_facets(body: &mut OrderedObject, prefs: &Prefs, state: &FilterState) {
    let selected_ratings: Vec<Value> = CONTENT_RATINGS
        .iter()
        .zip(&state.rating_checked)
        .filter(|(_, checked)| **checked)
        .map(|(id, _)| Value::from(age_rating_api(id)))
        .collect();
    if !selected_ratings.is_empty() {
        body.insert("age_rating", Value::Array(selected_ratings));
        if !prefs.show_pornographic() {
            body.insert("is_pornographic", Value::from(false));
        }
        if !prefs.show_disturbing() {
            body.insert("is_disturbing", Value::from(false));
        }
    }
    let selected_formats: Vec<Value> = FORMAT_OPTIONS
        .iter()
        .zip(&state.format_checked)
        .filter(|(_, checked)| **checked)
        .map(|(&name, _)| Value::from(name))
        .collect();
    if !selected_formats.is_empty() {
        body.insert("format", Value::Array(selected_formats));
    }
    let selected_statuses: Vec<Value> = STATUS_OPTIONS
        .iter()
        .zip(&state.status_checked)
        .filter(|(_, checked)| **checked)
        .map(|((_, val), _)| Value::from(*val))
        .collect();
    if !selected_statuses.is_empty() {
        body.insert("upload_status", Value::Array(selected_statuses));
    }
}

fn insert_sources(
    body: &mut OrderedObject,
    sources_list: &[(String, String)],
    source_checked: &[bool],
) -> Result<(), SourceError> {
    let selected_sources: Vec<Value> = sources_list
        .iter()
        .zip(source_checked)
        .filter(|(_, checked)| **checked)
        .map(|((id, _), _)| Value::from(id.as_str()))
        .collect();
    if selected_sources.len() > MAX_SOURCE_FILTER {
        return Err(SourceError::Other(format!(
            "Select at most {MAX_SOURCE_FILTER} sources in the Sources filter"
        )));
    }
    if !selected_sources.is_empty() {
        body.insert("source_id", Value::Array(selected_sources));
    }
    Ok(())
}

fn insert_genres(
    body: &mut OrderedObject,
    genres_list: &[(String, String)],
    genre_states: &[TriState],
    extra_excluded: &HashSet<String>,
    match_all: bool,
) {
    let mut include = Vec::new();
    let mut exclude: Vec<String> = Vec::new();
    for ((id, _), &state) in genres_list.iter().zip(genre_states) {
        match state {
            TriState::Include => include.push(Value::from(id.as_str())),
            TriState::Exclude => exclude.push(id.clone()),
            TriState::Ignore => {}
        }
    }
    for id in extra_excluded {
        exclude.push(id.clone());
    }
    if !include.is_empty() || !exclude.is_empty() {
        let mut obj = Map::new();
        if match_all {
            obj.insert("match_all".to_owned(), Value::from(true));
        }
        obj.insert("values".to_owned(), Value::Array(include));
        if !exclude.is_empty() {
            obj.insert(
                "exclude".to_owned(),
                Value::Array(exclude.into_iter().map(Value::from).collect()),
            );
        }
        body.insert("genres", Value::Object(obj));
    }
}

fn insert_tags(
    body: &mut OrderedObject,
    raw_input: &str,
    tag_data: &HashMap<String, String>,
    match_all: bool,
) {
    let trimmed = raw_input.trim();
    if trimmed.is_empty() {
        return;
    }
    let mut include = Vec::new();
    let mut exclude = Vec::new();
    for entry in trimmed.split(',').map(str::trim).filter(|s| !s.is_empty()) {
        let (is_exclude, name) = if let Some(rest) = entry.strip_prefix('-') {
            (true, rest.trim())
        } else {
            (false, entry)
        };
        if let Some(tag_id) = tag_data.get(&name.to_lowercase()) {
            if is_exclude {
                exclude.push(Value::from(tag_id.as_str()));
            } else {
                include.push(Value::from(tag_id.as_str()));
            }
        }
    }
    if !include.is_empty() || !exclude.is_empty() {
        let mut obj = Map::new();
        if match_all {
            obj.insert("match_all".to_owned(), Value::from(true));
        }
        obj.insert("values".to_owned(), Value::Array(include));
        if !exclude.is_empty() {
            obj.insert("exclude".to_owned(), Value::Array(exclude));
        }
        body.insert("tags", Value::Object(obj));
    }
}
