use ext_common::api::{Filter, FilterChange, MangasPage, Request, SManga, SourceError};
use serde::Deserialize;

use crate::filters::selected;
use crate::html::error;
use crate::parse::parse_status;
use crate::{MangaThemesia, form_post};

const SORT: &[(&str, &str)] = &[
    ("Default", "all"),
    ("A-Z", "title"),
    ("Z-A", "titlereverse"),
    ("Latest Update", "update"),
    ("Latest Added", "latest"),
    ("Popular", "popular"),
];
const STATUS: &[(&str, &str)] = &[
    ("All", "all"),
    ("Ongoing", "ongoing"),
    ("Complete", "completed"),
    ("Hiatus", "hiatus"),
];
const TYPE: &[(&str, &str)] = &[
    ("All", "all"),
    ("Manga", "manga"),
    ("Manhwa", "manhwa"),
    ("Manhua", "manhua"),
    ("Comic", "comic"),
];
const GENRES: &[(&str, &str)] = &[
    ("Abilities", "2"),
    ("Action", "3"),
    ("Adaptation", "4"),
    ("Adventure", "5"),
    ("Another Chance", "6"),
    ("Apocalypse", "7"),
    ("Based On A Novel", "8"),
    ("Cheat", "9"),
    ("Comedy", "10"),
    ("Conspiracy", "11"),
    ("Cultivation", "12"),
    ("Demon", "13"),
    ("Demon King", "14"),
    ("Dragon", "15"),
    ("Drama", "16"),
    ("Drop", "17"),
    ("Dungeon", "18"),
    ("Dungeons", "19"),
    ("Fantasy", "20"),
    ("Game", "21"),
    ("Genius", "22"),
    ("Ghosts", "23"),
    ("Harem", "24"),
    ("Hero", "25"),
    ("Hidden Identity", "26"),
    ("HighFantasy", "27"),
    ("Historical", "28"),
    ("Horror", "29"),
];

#[derive(Deserialize)]
struct Comic {
    title: String,
    id: String,
    image_url: Option<String>,
    long_description: Option<String>,
    status: Option<String>,
    #[serde(rename = "type")]
    kind: Option<String>,
    artist: Option<String>,
    author: Option<String>,
    serialization: Option<String>,
    genre_id: Option<String>,
}

fn labels(options: &[(&str, &str)]) -> Vec<String> {
    options
        .iter()
        .map(|(label, _)| (*label).to_owned())
        .collect()
}

#[must_use]
pub(crate) fn filters() -> Vec<Filter> {
    vec![
        Filter::Header {
            name: "Filters don't work with text search".to_owned(),
        },
        Filter::Select {
            name: "Sort By".to_owned(),
            values: labels(SORT),
            default: 0,
        },
        Filter::Select {
            name: "Status".to_owned(),
            values: labels(STATUS),
            default: 0,
        },
        Filter::Select {
            name: "Type".to_owned(),
            values: labels(TYPE),
            default: 0,
        },
        Filter::Group {
            name: "Genre".to_owned(),
            filters: GENRES
                .iter()
                .map(|(name, _)| Filter::CheckBox {
                    name: (*name).to_owned(),
                    default: false,
                })
                .collect(),
        },
    ]
}

fn genre_checks(changes: &[FilterChange]) -> Vec<&'static str> {
    let mut indices: Vec<usize> = changes
        .iter()
        .filter(|change| change.position == 4)
        .filter_map(|change| change.group_change.as_deref())
        .filter(|inner| inner.check_box_state == Some(true))
        .filter_map(|inner| usize::try_from(inner.position).ok())
        .collect();
    indices.sort_unstable();
    indices.dedup();
    indices
        .into_iter()
        .filter_map(|index| GENRES.get(index))
        .map(|(_, value)| *value)
        .collect()
}

fn post(source: &MangaThemesia, endpoint: &str, pairs: &[(&str, &str)]) -> Request {
    form_post(format!("{}/Index/{endpoint}", source.base_url()), pairs)
        .header("X-Requested-With", "XMLHttpRequest")
        .header("X-API-Request", "1")
}

pub(crate) async fn browse(source: &MangaThemesia, order: &str) -> Result<MangasPage, SourceError> {
    let pairs = [
        ("StatusValue", "all"),
        ("TypeValue", "all"),
        ("OrderValue", order),
    ];
    send_list(source, post(source, "filter_series", &pairs)).await
}

pub(crate) async fn search(
    source: &MangaThemesia,
    query: &str,
    changes: &[FilterChange],
) -> Result<MangasPage, SourceError> {
    if query.is_empty() {
        let mut pairs = vec![
            ("OrderValue", selected(changes, 1, SORT)),
            ("StatusValue", selected(changes, 2, STATUS)),
            ("TypeValue", selected(changes, 3, TYPE)),
        ];
        pairs.extend(
            genre_checks(changes)
                .into_iter()
                .map(|value| ("genres_checked[]", value)),
        );
        return send_list(source, post(source, "filter_series", &pairs)).await;
    }
    let pairs = [("search_value", query.trim())];
    send_list(source, post(source, "live_search", &pairs)).await
}

async fn send_list(source: &MangaThemesia, request: Request) -> Result<MangasPage, SourceError> {
    let response = source.send(request).await?;
    let comics: Vec<Comic> =
        serde_json::from_str(&response.text()).map_err(|err| error(err.to_string()))?;
    Ok(MangasPage {
        mangas: comics
            .into_iter()
            .map(|comic| entry(source, comic))
            .collect(),
        has_next_page: false,
    })
}

fn entry(source: &MangaThemesia, comic: Comic) -> SManga {
    let base = source.base_url();
    let status = parse_status(comic.status.as_deref(), &source.site);
    let author = [comic.author.as_deref(), comic.serialization.as_deref()]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(", ");
    let mut genres = Vec::new();
    if let Some(kind) = comic.kind.as_deref() {
        genres.push(capitalize(kind));
    }
    for id in comic
        .genre_id
        .as_deref()
        .unwrap_or_default()
        .split(',')
        .map(str::trim)
    {
        if let Some((name, _)) = GENRES.iter().find(|(_, value)| *value == id) {
            genres.push((*name).to_owned());
        }
    }
    SManga {
        url: format!(
            "{}/{}/#{}",
            source.site.manga_url_directory,
            slug(&comic.title),
            comic.id
        ),
        title: Some(comic.title),
        artist: comic.artist,
        author: Some(author),
        description: comic.long_description,
        genre: Some(genres.join(", ")),
        status,
        thumbnail_url: comic
            .image_url
            .map(|cover| format!("{base}/assets/images/{cover}")),
        initialized: true,
        ..SManga::default()
    }
}

fn capitalize(value: &str) -> String {
    let mut chars = value.chars();
    match chars.next() {
        Some(first) if first.is_lowercase() => first.to_uppercase().chain(chars).collect(),
        Some(first) => std::iter::once(first).chain(chars).collect(),
        None => String::new(),
    }
}

fn slug(title: &str) -> String {
    let lowered = title
        .trim()
        .to_lowercase()
        .replace('-', " ")
        .replace("'s", "s")
        .replace('\'', "");
    let mut collapsed = String::new();
    let mut in_gap = false;
    for ch in lowered.chars() {
        if ch.is_ascii_lowercase() || ch.is_ascii_digit() {
            collapsed.push(ch);
            in_gap = false;
        } else if !in_gap {
            collapsed.push('-');
            in_gap = true;
        }
    }
    collapsed
        .replace("-ll-", "ll-")
        .trim_matches('-')
        .to_owned()
}
