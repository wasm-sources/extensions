const GENRES: &[&str] = &[
    "4 Koma",
    "Action",
    "Adult",
    "Adventure",
    "Cars",
    "Comedy",
    "Cooking",
    "Crossdressing",
    "Dementia",
    "Demons",
    "Doujinshi",
    "Drama",
    "Ecchi",
    "Fantasy",
    "Game",
    "Gender Bender",
    "Gyaru",
    "Harem",
    "Historical",
    "Horror",
    "Isekai",
    "Josei",
    "Kids",
    "Loli",
    "Magic",
    "Manhua",
    "Manhwa",
    "Martial Arts",
    "Mature",
    "Mecha",
    "Medical",
    "Military",
    "Monster Girls",
    "Music",
    "Mystery",
    "One Shot",
    "Parody",
    "Police",
    "Post Apocalyptic",
    "Psychological",
    "Reincarnation",
    "Reverse Harem",
    "Romance",
    "Samurai",
    "School",
    "Sci-Fi",
    "Seinen",
    "Shota",
    "Shoujo",
    "Shoujo Ai",
    "Shounen",
    "Shounen Ai",
    "Slice of Life",
    "Smut",
    "Space",
    "Sports",
    "Super Power",
    "Supernatural",
    "Suspense",
    "Thriller",
    "Tragedy",
    "Unknown",
    "Vampire",
    "Webtoons",
    "Yaoi",
    "Youkai",
    "Yuri",
    "Zombies",
];
use ext_common::api::{Filter, FilterChange, Preference, TriState};
use serde::Serialize;

const SORT: &[(&str, &str)] = &[
    ("Update", ""),
    ("Popular", "Popular"),
    ("Top", "Top"),
    ("Release Year", "Release_Year"),
    ("Name Ascending", "Name_ASC"),
    ("Name Descending", "Name_DESC"),
];
const COUNTRY: &[(&str, &str)] = &[
    ("All", "ALL"),
    ("Japan", "JP"),
    ("China", "CN"),
    ("Korea", "KR"),
];

pub(crate) fn filters() -> Vec<Filter> {
    let select = |name: &str, values: &[(&str, &str)]| Filter::Select {
        name: name.into(),
        values: values.iter().map(|v| v.0.into()).collect(),
        default: 0,
    };
    vec![
        select("Sort", SORT),
        select("Countries", COUNTRY),
        Filter::Group {
            name: "Genres".into(),
            filters: GENRES
                .iter()
                .map(|g| Filter::TriState {
                    name: (*g).into(),
                    default: TriState::Ignore,
                })
                .collect(),
        },
    ]
}

fn selection(filters: &[FilterChange], pos: i32, values: &[(&str, &'static str)]) -> &'static str {
    filters
        .iter()
        .rev()
        .find(|f| f.position == pos)
        .and_then(|f| f.select_state)
        .and_then(|v| usize::try_from(v).ok())
        .and_then(|i| values.get(i))
        .or_else(|| values.first())
        .map_or("", |pair| pair.1)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Search<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    query: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    sort_by: Option<&'a str>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    genres: Vec<&'a str>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    exclude_genres: Vec<&'a str>,
    is_manga: bool,
    allow_adult: bool,
    allow_unknown: bool,
}
impl<'a> Search<'a> {
    pub(crate) fn new(query: &'a str, filters: &[FilterChange], allow_adult: bool) -> Self {
        let sort = selection(filters, 0, SORT);
        let mut states = [TriState::Ignore; GENRES.len()];
        for change in filters
            .iter()
            .filter(|f| f.position == 2)
            .filter_map(|f| f.group_change.as_ref())
        {
            if let Ok(i) = usize::try_from(change.position)
                && let Some(state) = states.get_mut(i)
                && let Some(value) = change.tri_state
            {
                *state = value;
            }
        }
        let genres = |wanted| {
            GENRES
                .iter()
                .zip(states)
                .filter_map(|(name, state)| (state == wanted).then_some(*name))
                .collect()
        };
        Self {
            query: (!query.is_empty()).then_some(query),
            sort_by: (!sort.is_empty()).then_some(sort),
            genres: genres(TriState::Include),
            exclude_genres: genres(TriState::Exclude),
            is_manga: true,
            allow_adult,
            allow_unknown: false,
        }
    }
    pub(crate) fn related(genres: Vec<&'a str>, adult: bool) -> Self {
        Self {
            genres,
            ..Self::new("", &[], adult)
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Variables<'a> {
    search: Search<'a>,
    size: usize,
    page: i32,
    translation_type: &'static str,
    country_origin: &'static str,
}
pub(crate) fn variables<'a>(
    page: i32,
    query: &'a str,
    filters: &[FilterChange],
    adult: bool,
) -> Variables<'a> {
    Variables {
        search: Search::new(query, filters, adult),
        size: crate::LIMIT,
        page,
        translation_type: "sub",
        country_origin: selection(filters, 1, COUNTRY),
    }
}

#[derive(Default)]
pub(crate) struct Preferences {
    pub quality: Option<String>,
    pub adult: bool,
}
impl Preferences {
    pub(crate) fn list(&self) -> Vec<Preference> {
        vec![
            Preference::ListPreference {
                key: Some("pref_quality".into()),
                title: Some("Image Quality".into()),
                summary: Some(
                    "Warning: Wp quality servers can be slow and might not work sometimes".into(),
                ),
                visible: true,
                enabled: true,
                current_value: Some(self.quality.as_deref().unwrap_or("original").into()),
                default: Some("original".into()),
                entries: ["Original", "Wp-800", "Wp-480"].map(String::from).into(),
                entry_values: ["original", "800", "480"].map(String::from).into(),
            },
            Preference::SwitchPreference {
                key: Some("pref_adult".into()),
                title: Some("Show Adult Content".into()),
                summary: None,
                visible: true,
                enabled: true,
                current_value: Some(self.adult),
                default: false,
            },
        ]
    }
}
