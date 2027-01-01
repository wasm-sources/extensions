use ext_common::api::{Filter, FilterChange, SortSelection, TriState};
use url::form_urlencoded;

use crate::BASE_URL;
use crate::dto::{FilterDataDto, ValueDto};

pub(crate) const POPULAR_SORT: i32 = 2;
pub(crate) const LATEST_SORT: i32 = 0;

const SORTS: &[(&str, &str)] = &[
    ("Update time", "update"),
    ("Newest added", "create"),
    ("Popularity", "popular"),
    ("Rating", "rating"),
    ("Chapters", "chapters"),
    ("Title", "az"),
];

const SORT_POSITION: i32 = 0;
const TYPE_POSITION: i32 = 1;
const STATUS_POSITION: i32 = 2;
const CONTENT_POSITION: i32 = 3;
const DEMOGRAPHIC_POSITION: i32 = 4;
const GENRE_POSITION: i32 = 5;
const TAG_POSITION: i32 = 6;

fn filter_hint(lang: &str) -> &'static str {
    match lang {
        "ar" => "اضغط على 'إعادة تعيين' لتحميل الفلاتر",
        "de" => "Tippe auf „Zurücksetzen“, um die Filter zu laden",
        "es" | "es-419" => "Pulse 'Restablecer' para cargar los filtros",
        "ja" => "「リセット」をタップしてフィルターを読み込む",
        "pt-BR" => "Toque em 'Redefinir' para carregar os filtros",
        "ru" => "Нажмите «Сбросить», чтобы загрузить фильтры",
        "uk" => "Натисніть «Скинути», щоб завантажити фільтри",
        _ => "Tap 'Reset' to load filters",
    }
}

fn capitalize(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}

fn select(name: &str, options: &[ValueDto]) -> Filter {
    let values = std::iter::once("All".to_owned())
        .chain(options.iter().map(|option| capitalize(&option.value)))
        .collect();
    Filter::Select {
        name: name.to_owned(),
        values,
        default: 0,
    }
}

fn tri_state_group(name: &str, options: &[crate::dto::NamedDto]) -> Filter {
    Filter::Group {
        name: name.to_owned(),
        filters: options
            .iter()
            .map(|option| Filter::TriState {
                name: option.name.clone(),
                default: TriState::Ignore,
            })
            .collect(),
    }
}

pub(crate) fn build(lang: &str, data: Option<&FilterDataDto>) -> Vec<Filter> {
    let sort = Filter::Sort {
        name: "Sort by".to_owned(),
        values: SORTS.iter().map(|(label, _)| (*label).to_owned()).collect(),
        default: Some(SortSelection {
            index: POPULAR_SORT,
            ascending: false,
        }),
    };
    let mut filters = vec![sort];
    match data {
        None => filters.extend([
            Filter::Separator {
                name: String::new(),
            },
            Filter::Header {
                name: filter_hint(lang).to_owned(),
            },
        ]),
        Some(data) => filters.extend([
            select("Type", &data.types),
            select("Status", &data.statuses),
            select("Content rating", &data.content),
            select("Demographic", &data.demographics),
            tri_state_group("Genres", &data.genres),
            tri_state_group("Tags", &data.tags),
        ]),
    }
    filters
}

pub(crate) fn sort_from(changes: &[FilterChange], default: i32) -> (i32, bool) {
    let sort = changes
        .iter()
        .rev()
        .find(|change| change.position == SORT_POSITION)
        .and_then(|change| change.sort_state);
    match sort {
        Some(state) => (state.index, state.ascending),
        None => (default, false),
    }
}

fn selected_value(changes: &[FilterChange], position: i32, options: &[ValueDto]) -> Option<String> {
    let state = changes
        .iter()
        .rev()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)?;
    let index = usize::try_from(state).ok()?.checked_sub(1)?;
    options.get(index).map(|option| option.value.clone())
}

fn tri_state_names(
    changes: &[FilterChange],
    position: i32,
    names: &[crate::dto::NamedDto],
    wanted: TriState,
) -> Vec<String> {
    names
        .iter()
        .enumerate()
        .filter(|(index, _)| {
            changes
                .iter()
                .rev()
                .filter(|change| change.position == position)
                .filter_map(|change| change.group_change.as_deref())
                .find(|child| usize::try_from(child.position) == Ok(*index))
                .and_then(|child| child.tri_state)
                == Some(wanted)
        })
        .map(|(_, option)| option.name.clone())
        .collect()
}

fn component(value: &str) -> String {
    form_urlencoded::byte_serialize(value.as_bytes())
        .collect::<String>()
        .replace('+', "%20")
}

fn list_pair(key: &str, values: &[String]) -> Option<String> {
    (!values.is_empty()).then(|| {
        let joined = values
            .iter()
            .map(|value| component(value))
            .collect::<Vec<_>>()
            .join(",");
        format!("{key}={joined}")
    })
}

pub(crate) fn search_url(
    lang: &str,
    page: i32,
    query: &str,
    sort: (i32, bool),
    changes: &[FilterChange],
    data: Option<&FilterDataDto>,
) -> String {
    let mut pairs: Vec<String> = Vec::new();
    let query = query.trim();
    if !query.is_empty() {
        pairs.push(format!("q={}", component(query)));
    }
    pairs.push(format!("langs={}", component(lang)));
    let (sort_index, ascending) = sort;
    let sort_value = usize::try_from(sort_index)
        .ok()
        .and_then(|index| SORTS.get(index))
        .map_or("popular", |(_, value)| *value);
    pairs.push(format!("sort={sort_value}"));
    pairs.push(format!("dir={}", if ascending { "asc" } else { "desc" }));
    if let Some(data) = data {
        let genres = tri_state_names(changes, GENRE_POSITION, &data.genres, TriState::Include);
        let without = tri_state_names(changes, GENRE_POSITION, &data.genres, TriState::Exclude);
        pairs.extend(list_pair("genre", &genres));
        pairs.extend(list_pair("without", &without));
        let tags = tri_state_names(changes, TAG_POSITION, &data.tags, TriState::Include);
        let without_tags = tri_state_names(changes, TAG_POSITION, &data.tags, TriState::Exclude);
        pairs.extend(list_pair("tags", &tags));
        pairs.extend(list_pair("withoutTags", &without_tags));
        let selects = [
            ("type", TYPE_POSITION, &data.types),
            ("status", STATUS_POSITION, &data.statuses),
            ("content", CONTENT_POSITION, &data.content),
            ("demographic", DEMOGRAPHIC_POSITION, &data.demographics),
        ];
        for (key, position, options) in selects {
            if let Some(value) = selected_value(changes, position, options) {
                pairs.push(format!("{key}={}", component(&value)));
            }
        }
    }
    if page > 1 {
        pairs.push(format!("page={page}"));
    }
    format!("{BASE_URL}/browse?{}", pairs.join("&"))
}
