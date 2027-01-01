#[cfg(target_arch = "wasm32")]
mod wasm;

mod dto;
mod turbo;

use std::sync::{Arc, LazyLock, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use percent_encoding::{AsciiSet, CONTROLS, NON_ALPHANUMERIC, utf8_percent_encode};
use regex::Regex;
use serde_json::Map;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{
    BrowseComic, BrowseData, Comic, ComicPage, ComicPageData, Tag, parse_description,
};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://tailspace.com";
const HOST: &str = "tailspace.com";
const PAGES_PATH: &str = "https://pics.tailspace.com";
const SOURCE_ID: i64 = 9_002_977_233_306_000_351;
const BROWSE_ROUTE: &str = "routes/pages/browse/BrowsePage";
const COMIC_ROUTE: &str = "routes/pages/comic/ComicPage";
const PREF_COALESCE_SERIES: &str = "pref_coalesce_series";

const SORTS: &[(&str, &str)] = &[
    ("Updated", ""),
    ("Trending", "trending"),
    ("Score (popularity)", "score-(popularity)"),
    ("Average score (quality)", "average-score (quality)"),
    ("Most pages", "most-pages"),
    ("Fewest pages", "fewest-pages"),
    ("Random", "random"),
];

const CATEGORIES: &[&str] = &["Male", "Female", "Intersex", "Mix"];

const OKHTTP_QUERY_SET: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~')
    .remove(b'*');

const OKHTTP_PATH_SEGMENT_SET: &AsciiSet = &CONTROLS
    .add(b' ')
    .add(b'"')
    .add(b'<')
    .add(b'>')
    .add(b'^')
    .add(b'`')
    .add(b'{')
    .add(b'}')
    .add(b'|')
    .add(b'/')
    .add(b'\\')
    .add(b'?')
    .add(b'#')
    .add(b'%');

static PART_SUFFIX: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(
        r"(?i)\s*(?:[-\u{2013}\u{2014}:,|]\s*|\()?(?:\b(?:chapter|chap|ch|part|pt|vol|volume|issue|episode|ep|act)\b\.?\s*)+#?[0-9]+\b.*$",
    )
    .ok()
});

pub struct Tailspace {
    info: SourceInfo,
    net: Net,
    coalesce_series: Mutex<bool>,
}

impl Tailspace {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Tailspace".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("Tailspace ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            coalesce_series: Mutex::new(true),
        }
    }

    fn coalesce(&self) -> bool {
        match self.coalesce_series.lock() {
            Ok(value) => *value,
            Err(_) => true,
        }
    }

    async fn read_browse(
        &self,
        page: i32,
        params: &[(&str, String)],
    ) -> Result<BrowseData, SourceError> {
        let response = self
            .net
            .send(Request::get(browse_url(page, params)))
            .await?
            .success()?;
        turbo::parse_route(&response.body, BROWSE_ROUTE)
    }

    async fn browse(
        &self,
        page: i32,
        params: &[(&str, String)],
    ) -> Result<MangasPage, SourceError> {
        let data = self.read_browse(page, params).await?;
        let coalesce = self.coalesce();
        let mut mangas = Vec::new();
        for entry in &data.comics_and_ads {
            if entry.get("slug").is_none() {
                continue;
            }
            let comic: BrowseComic = serde_json::from_value(entry.clone())
                .map_err(|error| SourceError::Other(format!("browse comic: {error}")))?;
            mangas.push(comic.to_smanga(coalesce));
        }
        Ok(MangasPage {
            mangas,
            has_next_page: page < data.number_of_pages,
        })
    }

    async fn get_comic(&self, slug: &str) -> Result<Option<Comic>, SourceError> {
        let response = self
            .net
            .send(Request::get(comic_data_url(slug)).header("X-Requested-With", "XMLHttpRequest"))
            .await?
            .success()?;
        let data: ComicPageData = turbo::parse_route(&response.body, COMIC_ROUTE)?;
        Ok(data.comic)
    }

    async fn get_series(&self, comic: Comic) -> Result<Vec<Comic>, SourceError> {
        let mut series = std::collections::VecDeque::new();
        let mut seen = std::collections::HashSet::new();
        seen.insert(comic.id);
        let mut previous = comic.previous.as_ref().map(|linked| linked.slug.clone());
        series.push_back(comic);
        while let Some(slug) = previous {
            let Some(next) = self.get_comic(&slug).await? else {
                break;
            };
            if !seen.insert(next.id) {
                break;
            }
            previous = next.previous.as_ref().map(|linked| linked.slug.clone());
            series.push_front(next);
        }
        while let Some(slug) = series
            .back()
            .and_then(|comic| comic.next.as_ref())
            .map(|linked| linked.slug.clone())
        {
            let Some(next) = self.get_comic(&slug).await? else {
                break;
            };
            if !seen.insert(next.id) {
                break;
            }
            series.push_back(next);
        }
        Ok(series.into())
    }

    async fn manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        if url.host_str() != Some(HOST) {
            return Ok(None);
        }
        let segments: Vec<&str> = url.path_segments().into_iter().flatten().collect();
        if segments.first() != Some(&"c") {
            return Ok(None);
        }
        let Some(slug) = segments.get(1).filter(|slug| !slug.is_empty()) else {
            return Ok(None);
        };
        let Some(comic) = self.get_comic(slug).await? else {
            return Ok(None);
        };
        let title = if self.coalesce() {
            series_title(&comic.name)
        } else {
            comic.name.clone()
        };
        Ok(Some(SManga {
            url: comic.slug.clone(),
            title: Some(title),
            thumbnail_url: Some(thumbnail_url(comic.id, comic.thumbnail_version)),
            update_strategy: UpdateStrategy::AlwaysUpdate,
            ..SManga::default()
        }))
    }

    fn build_preferences(&self) -> Vec<Preference> {
        vec![Preference::SwitchPreference {
            key: Some(PREF_COALESCE_SERIES.to_owned()),
            title: Some("Coalesce series".to_owned()),
            summary: Some("Combine the linked parts of a series into a single entry".to_owned()),
            visible: true,
            enabled: true,
            current_value: Some(self.coalesce()),
            default: true,
        }]
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }
}

impl BrowseComic {
    fn to_smanga(&self, coalesce: bool) -> SManga {
        let title = if coalesce {
            series_title(&self.name)
        } else {
            self.name.clone()
        };
        SManga {
            url: self.slug.clone(),
            title: Some(title),
            thumbnail_url: Some(thumbnail_url(self.id, self.thumbnail_version)),
            author: self.artist_name.clone(),
            artist: self.artist_name.clone(),
            genre: genres(
                std::iter::once(self.category.as_deref()),
                std::iter::once(self.is_sfw),
                self.tags.as_deref().unwrap_or_default(),
            ),
            status: parse_status(&[self.state.as_deref()]),
            update_strategy: UpdateStrategy::AlwaysUpdate,
            ..SManga::default()
        }
    }
}

impl Comic {
    fn artists(&self) -> Option<String> {
        let mut names: Vec<&str> = Vec::new();
        for name in self
            .artist
            .iter()
            .chain(self.additional_artists.iter().flatten())
            .map(|artist| artist.name.as_str())
        {
            if !names.contains(&name) {
                names.push(name);
            }
        }
        let joined = names.join(", ");
        (!joined.is_empty()).then_some(joined)
    }
}

fn series_title(name: &str) -> String {
    let Some(pattern) = PART_SUFFIX.as_ref() else {
        return name.to_owned();
    };
    let stripped = pattern.replace_all(name, "").trim().to_owned();
    if stripped.is_empty() {
        name.to_owned()
    } else {
        stripped
    }
}

#[expect(
    clippy::as_conversions,
    clippy::cast_precision_loss,
    reason = "chapter positions are small"
)]
fn chapter_number(index: usize) -> f32 {
    (index + 1) as f32
}

fn thumbnail_url(id: i64, version: Option<i32>) -> String {
    format!(
        "{PAGES_PATH}/comics/{id}/thumbnail-2x.webp?v={}",
        version.unwrap_or(0)
    )
}

fn genres<'a>(
    categories: impl IntoIterator<Item = Option<&'a str>>,
    sfw: impl IntoIterator<Item = Option<bool>>,
    tags: &[Tag],
) -> Option<String> {
    let mut genres: Vec<String> = Vec::new();
    for category in categories.into_iter().flatten() {
        if !genres.iter().any(|genre| genre == category) {
            genres.push(category.to_owned());
        }
    }
    for safe in sfw.into_iter().flatten() {
        let label = if safe { "Safe-ish" } else { "Explicit" };
        if !genres.iter().any(|genre| genre == label) {
            genres.push(label.to_owned());
        }
    }
    for tag in tags {
        if !genres.iter().any(|genre| genre == &tag.name) {
            genres.push(tag.name.clone());
        }
    }
    (!genres.is_empty()).then(|| genres.join(", "))
}

fn parse_status(states: &[Option<&str>]) -> i32 {
    if states.contains(&Some("wip")) {
        return 1;
    }
    if !states.is_empty() && states.iter().all(|state| *state == Some("finished")) {
        return 2;
    }
    0
}

fn encode_query(value: &str) -> String {
    utf8_percent_encode(value, OKHTTP_QUERY_SET).to_string()
}

fn encode_segment(value: &str) -> String {
    utf8_percent_encode(value, OKHTTP_PATH_SEGMENT_SET).to_string()
}

fn browse_url(page: i32, params: &[(&str, String)]) -> String {
    let mut url = format!(
        "{BASE_URL}/browse.data?_routes={}&page={page}",
        encode_query(BROWSE_ROUTE)
    );
    for (key, value) in params {
        url.push('&');
        url.push_str(&encode_query(key));
        url.push('=');
        url.push_str(&encode_query(value));
    }
    url
}

fn comic_url(slug: &str) -> String {
    format!("{BASE_URL}/c/{}", encode_segment(slug))
}

fn comic_data_url(slug: &str) -> String {
    format!(
        "{BASE_URL}/c/{}?_routes={}",
        encode_segment(&format!("{slug}.data")),
        encode_query(COMIC_ROUTE)
    )
}

fn search_params(query: &str, filters: &[FilterChange]) -> Vec<(&'static str, String)> {
    let mut params: Vec<(&'static str, String)> = Vec::new();
    if !query.trim().is_empty() {
        params.push(("search", query.trim().to_owned()));
    }
    let mut sort = 1_usize;
    let mut categories = [false; CATEGORIES.len()];
    let mut finished = false;
    let mut sfw = false;
    for change in filters {
        match change.position {
            0 => {
                if let Some(state) = change
                    .select_state
                    .and_then(|state| usize::try_from(state).ok())
                {
                    sort = state;
                }
            }
            1 => {
                if let Some(inner) = change.group_change.as_deref()
                    && inner.check_box_state == Some(true)
                    && let Ok(index) = usize::try_from(inner.position)
                    && let Some(slot) = categories.get_mut(index)
                {
                    *slot = true;
                }
            }
            2 => finished = change.check_box_state == Some(true),
            3 => sfw = change.check_box_state == Some(true),
            _ => {}
        }
    }
    if let Some((_, value)) = SORTS.get(sort)
        && !value.is_empty()
    {
        params.push(("sort", (*value).to_owned()));
    }
    for (index, checked) in categories.iter().enumerate() {
        if *checked && let Some(name) = CATEGORIES.get(index) {
            params.push(("c", (*name).to_owned()));
        }
    }
    if finished {
        params.push(("finishedOnly", "true".to_owned()));
    }
    if sfw {
        params.push(("sfwOnly", "true".to_owned()));
    }
    params
}

#[async_trait]
impl Source for Tailspace {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Select {
                name: "Sort by".to_owned(),
                values: SORTS.iter().map(|(label, _)| (*label).to_owned()).collect(),
                default: 1,
            },
            Filter::Group {
                name: "Categories".to_owned(),
                filters: CATEGORIES
                    .iter()
                    .map(|name| Filter::CheckBox {
                        name: (*name).to_owned(),
                        default: false,
                    })
                    .collect(),
            },
            Filter::CheckBox {
                name: "Finished only".to_owned(),
                default: false,
            },
            Filter::CheckBox {
                name: "Safe-ish only".to_owned(),
                default: false,
            },
            Filter::Header {
                name: "Tap 'Reset' to load tags".to_owned(),
            },
            Filter::Separator {
                name: String::new(),
            },
            Filter::Header {
                name: "Tap 'Reset' to load filters".to_owned(),
            },
        ])
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self.build_preferences())
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if position == 0
            && let PrefValue::Bool(coalesce) = value
            && let Ok(mut guard) = self.coalesce_series.lock()
        {
            *guard = coalesce;
        }
        Ok(self.build_preferences())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.browse(page, &[("sort", "trending".to_owned())]).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.browse(page, &[]).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Ok(url) = Url::parse(query.trim())
            && matches!(url.scheme(), "http" | "https")
        {
            let mangas = self.manga_by_url(&url).await?.into_iter().collect();
            return Ok(MangasPage {
                mangas,
                has_next_page: false,
            });
        }
        let params = search_params(query, filters);
        self.browse(page, &params).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let comic = self
            .get_comic(&manga.url)
            .await?
            .ok_or_else(|| SourceError::Other("Comic not found".to_owned()))?;
        let coalesce = self.coalesce();
        let series = if coalesce {
            self.get_series(comic).await?
        } else {
            vec![comic]
        };
        let first = series
            .first()
            .ok_or_else(|| SourceError::Other("Comic not found".to_owned()))?;
        let mut updated = manga;
        updated.initialized = true;
        updated.title = Some(if coalesce {
            series_title(&first.name)
        } else {
            first.name.clone()
        });
        updated.thumbnail_url = Some(thumbnail_url(first.id, first.thumbnail_version));
        updated.author = first.artists();
        updated.artist = first.artists();
        updated.description = match series
            .iter()
            .filter_map(|comic| comic.description.as_deref())
            .find(|description| !description.trim().is_empty())
        {
            Some(description) => Some(parse_description(description)?),
            None => None,
        };
        updated.genre = genres(
            series.iter().map(|comic| comic.category.as_deref()),
            series.iter().map(|comic| comic.is_sfw),
            &series
                .iter()
                .flat_map(|comic| comic.tags.iter().flatten())
                .cloned()
                .collect::<Vec<Tag>>(),
        );
        updated.status = parse_status(
            &series
                .iter()
                .map(|comic| comic.state.as_deref())
                .collect::<Vec<_>>(),
        );
        let single = series.len() == 1;
        let mut chapters: Vec<SChapter> = series
            .iter()
            .enumerate()
            .map(|(index, comic)| SChapter {
                url: comic.slug.clone(),
                name: if single {
                    "Chapter".to_owned()
                } else {
                    comic.name.clone()
                },
                chapter_number: chapter_number(index),
                date_upload: comic.published.unwrap_or(0),
                scanlator: None,
                memo: Map::new(),
                ..Default::default()
            })
            .collect();
        chapters.reverse();
        Ok(MangaUpdate {
            manga: updated,
            chapters,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|manga| comic_url(&manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(comic_url(&chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let comic = self
            .get_comic(&chapter.url)
            .await?
            .ok_or_else(|| SourceError::Other("Comic not found".to_owned()))?;
        let mut pages: Vec<&ComicPage> =
            comic.pages.as_deref().unwrap_or_default().iter().collect();
        pages.sort_by_key(|page| page.page_number);
        Ok(pages
            .into_iter()
            .enumerate()
            .map(|(index, page)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(format!(
                    "{PAGES_PATH}/comics/{}/{}.{}",
                    comic.id,
                    page.token,
                    page.file_type.as_deref().unwrap_or("jpg")
                )),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .filter(|url| !url.is_empty())
            .ok_or_else(|| SourceError::Other("missing image url".to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
        let fetched = self.fetch_to_file(&url).await?;
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_to_file(url).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ext_common::api::TriState;

    #[test]
    fn strips_part_markers_from_series_titles() {
        assert_eq!(series_title("Animal Passion Part 3"), "Animal Passion");
        assert_eq!(
            series_title("NON-ENTITY Chapter 2: Involuntary"),
            "NON-ENTITY"
        );
        assert_eq!(series_title("Into the Woods Pt. 2"), "Into the Woods");
        assert_eq!(series_title("Lovely Pets : Chapter 2"), "Lovely Pets");
        assert_eq!(series_title("Predator Vol 4: Subtitle"), "Predator");
    }

    #[test]
    fn keeps_titles_without_a_part_marker() {
        assert_eq!(
            series_title("12 Tales of Christmas:"),
            "12 Tales of Christmas:"
        );
        assert_eq!(series_title("horse."), "horse.");
        assert_eq!(
            series_title("Roommates (Black-Kitten)"),
            "Roommates (Black-Kitten)"
        );
    }

    #[test]
    fn does_not_strip_a_title_that_is_only_a_marker() {
        assert_eq!(series_title("Chapter 3"), "Chapter 3");
    }

    #[test]
    fn builds_thumbnail_urls_with_a_zero_version() {
        assert_eq!(
            thumbnail_url(7871, Some(1_796_153_738)),
            "https://pics.tailspace.com/comics/7871/thumbnail-2x.webp?v=1796153738"
        );
        assert_eq!(
            thumbnail_url(7871, None),
            "https://pics.tailspace.com/comics/7871/thumbnail-2x.webp?v=0"
        );
    }

    #[test]
    fn joins_genres_categories_and_tags_in_order() {
        let tags = vec![
            Tag {
                name: "anal".to_owned(),
            },
            Tag {
                name: "Mix".to_owned(),
            },
        ];
        assert_eq!(
            genres([Some("Mix")], [Some(false)], &tags).as_deref(),
            Some("Mix, Explicit, anal")
        );
        assert_eq!(genres([None], [None], &[]), None);
        assert_eq!(
            genres([Some("Male")], [Some(true)], &[]).as_deref(),
            Some("Male, Safe-ish")
        );
    }

    #[test]
    fn maps_states_to_manga_status() {
        assert_eq!(parse_status(&[Some("wip")]), 1);
        assert_eq!(parse_status(&[Some("finished"), Some("finished")]), 2);
        assert_eq!(parse_status(&[Some("finished"), Some("wip")]), 1);
        assert_eq!(parse_status(&[Some("finished"), None]), 0);
        assert_eq!(parse_status(&[]), 0);
    }

    #[test]
    fn parses_description_documents() {
        let doc = r#"{"type":"doc","content":[{"type":"paragraph","content":[{"type":"text","text":"old comic OLD"}]}]}"#;
        assert_eq!(parse_description(doc).unwrap(), "old comic OLD");
        assert_eq!(parse_description("plain text").unwrap(), "plain text");
        assert!(parse_description("{not json").is_err());
    }

    #[test]
    fn builds_browse_urls_in_request_order() {
        assert_eq!(
            browse_url(2, &[("sort", "trending".to_owned())]),
            "https://tailspace.com/browse.data?_routes=routes%2Fpages%2Fbrowse%2FBrowsePage&page=2&sort=trending"
        );
        assert_eq!(
            browse_url(1, &[("search", "love".to_owned())]),
            "https://tailspace.com/browse.data?_routes=routes%2Fpages%2Fbrowse%2FBrowsePage&page=1&search=love"
        );
    }

    #[test]
    fn encodes_query_values_like_okhttp() {
        assert_eq!(encode_query("score-(popularity)"), "score-%28popularity%29");
        assert_eq!(
            encode_query("average-score (quality)"),
            "average-score%20%28quality%29"
        );
        assert_eq!(
            encode_query("routes/pages/browse/BrowsePage"),
            "routes%2Fpages%2Fbrowse%2FBrowsePage"
        );
    }

    #[test]
    fn encodes_path_segments_like_okhttp() {
        assert_eq!(comic_url("horse."), "https://tailspace.com/c/horse.");
        assert_eq!(
            comic_url("/zzzz-missing"),
            "https://tailspace.com/c/%2Fzzzz-missing"
        );
        assert_eq!(
            comic_data_url("/zzzz-missing"),
            "https://tailspace.com/c/%2Fzzzz-missing.data?_routes=routes%2Fpages%2Fcomic%2FComicPage"
        );
        assert_eq!(
            comic_data_url("Morning Commute"),
            "https://tailspace.com/c/Morning%20Commute.data?_routes=routes%2Fpages%2Fcomic%2FComicPage"
        );
    }

    #[test]
    fn defaults_search_to_trending_and_applies_changes() {
        assert_eq!(
            search_params("love", &[]),
            vec![
                ("search", "love".to_owned()),
                ("sort", "trending".to_owned())
            ]
        );
        let updates = FilterChange {
            position: 0,
            select_state: Some(0),
            ..FilterChange::default()
        };
        assert_eq!(search_params("", &[updates]), vec![]);
        let categories = FilterChange {
            position: 1,
            group_change: Some(Box::new(FilterChange {
                position: 3,
                check_box_state: Some(true),
                ..FilterChange::default()
            })),
            ..FilterChange::default()
        };
        assert_eq!(
            search_params("", &[categories]),
            vec![("sort", "trending".to_owned()), ("c", "Mix".to_owned())]
        );
    }

    #[test]
    fn ignores_inactive_tristate_filters() {
        let change = FilterChange {
            position: 4,
            group_change: Some(Box::new(FilterChange {
                position: 0,
                tri_state: Some(TriState::Include),
                ..FilterChange::default()
            })),
            ..FilterChange::default()
        };
        assert_eq!(
            search_params("", &[change]),
            vec![("sort", "trending".to_owned())]
        );
    }
}
