#[cfg(target_arch = "wasm32")]
mod wasm;

mod astro;
mod dto;
mod filters;
mod html;

use std::fmt::Write as _;
use std::sync::{Arc, LazyLock, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference,
    ProgressTx, SChapter, SManga, SortSelection, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::Html;

use crate::dto::{
    ChapterListDto, DataDto, MangaDetailsDto, MangaDto, MangaUrlDto, PageDto, PageListDto,
};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

static URL_RANDOM_PART: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"-[a-z0-9]{8}$").ok());

const BASE_URL: &str = "https://asurascans.com";
const API_URL: &str = "https://api.asurascans.com/api";
const PER_PAGE_LIMIT: i32 = 20;
const PREF_HIDE_PREMIUM_CHAPTERS: &str = "pref_hide_premium_chapters";

pub struct Asurascans {
    info: SourceInfo,
    net: Net,
    now: Clock,
    hide_premium: Mutex<bool>,
}

impl Asurascans {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: 6_247_824_327_199_706_550,
                name: "Asura Scans".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("Asura Scans ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            now,
            hide_premium: Mutex::new(true),
        }
    }

    fn hide_premium(&self) -> bool {
        self.hide_premium.lock().is_ok_and(|guard| *guard)
    }

    fn manga_url(manga: &SManga) -> String {
        let slug = manga
            .memo
            .get("slug")
            .and_then(serde_json::Value::as_str)
            .map_or_else(|| manga_slug(&manga.url), str::to_owned);
        format!("{BASE_URL}/comics/{slug}")
    }

    fn chapter_url(chapter: &SChapter) -> Result<String, SourceError> {
        let slug = chapter
            .memo
            .get("mangaSlug")
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| SourceError::Other("Refresh Chapter List".to_owned()))?;
        let number = chapter
            .url
            .split_once("/chapter/")
            .map_or(chapter.url.as_str(), |(_, number)| number);
        Ok(format!("{BASE_URL}/comics/{slug}/chapter/{number}"))
    }

    async fn list(&self, query: &ListQuery<'_>) -> Result<MangasPage, SourceError> {
        let url = list_url(query);
        let response: DataDto<Vec<MangaDto>> = self.get_json(url).await?;
        let meta = response
            .meta
            .ok_or_else(|| SourceError::Other("missing meta".to_owned()))?;
        Ok(MangasPage {
            mangas: response
                .data
                .unwrap_or_default()
                .iter()
                .map(|manga| manga.to_smanga(BASE_URL))
                .collect(),
            has_next_page: meta.has_more,
        })
    }

    async fn get_json<T: serde::de::DeserializeOwned>(
        &self,
        url: String,
    ) -> Result<T, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        serde_json::from_str(&response.text())
            .map_err(|error| SourceError::Other(format!("json: {error}")))
    }
}

struct ListQuery<'a> {
    page: i32,
    query: &'a str,
    sort: usize,
    ascending: bool,
    status: &'a str,
    kind: &'a str,
    min_chapters: &'a str,
}

fn encode(value: &str) -> String {
    let mut out = String::new();
    for byte in value.bytes() {
        let ch = char::from(byte);
        if ch.is_ascii_alphanumeric() || "-._~!$'()*+,;=:@/".contains(ch) {
            out.push(ch);
        } else {
            let _formatted = write!(out, "%{byte:02X}");
        }
    }
    out
}

fn list_url(query: &ListQuery<'_>) -> String {
    let offset = (query.page - 1) * PER_PAGE_LIMIT;
    let mut url = format!("{API_URL}/series?offset={offset}&limit={PER_PAGE_LIMIT}");
    if !query.query.trim().is_empty() {
        let _formatted = write!(url, "&search={}", encode(query.query));
    }
    let sort = filters::value_at(filters::SORTS, query.sort);
    let order = if query.ascending { "asc" } else { "desc" };
    let _formatted = write!(url, "&sort={sort}&order={order}");
    if !query.status.is_empty() {
        let _formatted = write!(url, "&status={}", encode(query.status));
    }
    if !query.kind.is_empty() {
        let _formatted = write!(url, "&type={}", encode(query.kind));
    }
    if !query.min_chapters.is_empty() {
        let _formatted = write!(url, "&min_chapters={}", encode(query.min_chapters));
    }
    url
}

fn manga_slug(url: &str) -> String {
    if let Some(rest) = url.split_once("/series/").map(|(_, rest)| rest) {
        return rest.split('/').next().unwrap_or("").to_owned();
    }
    if let Some(rest) = url.split_once("/comics/").map(|(_, rest)| rest) {
        return rest.split('/').next().unwrap_or("").to_owned();
    }
    if let Some(rest) = url.split_once("/manga/").map(|(_, rest)| rest) {
        let rest = rest.trim_end_matches('/');
        let without_prefix = rest
            .split_once('-')
            .filter(|(prefix, _)| prefix.chars().all(|ch| ch.is_ascii_digit()))
            .map_or(rest, |(_, slug)| slug);
        return without_prefix.to_owned();
    }
    url.trim_matches('/').to_owned()
}

fn sort_selection(changes: &[FilterChange]) -> SortSelection {
    changes
        .iter()
        .find(|change| change.position == 0)
        .and_then(|change| change.sort_state)
        .unwrap_or(SortSelection {
            index: 0,
            ascending: false,
        })
}

fn select_state(changes: &[FilterChange], position: i32) -> usize {
    changes
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .unwrap_or(0)
}

fn text_state(changes: &[FilterChange], position: i32) -> String {
    changes
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.text_state.clone())
        .unwrap_or_default()
}

#[async_trait]
impl Source for Asurascans {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let mut filters = filters::filter_list();
        filters.push(Filter::Separator {
            name: String::new(),
        });
        filters.push(Filter::Header {
            name: "Tap 'Reset' to load filters".to_owned(),
        });
        Ok(filters)
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(vec![Preference::SwitchPreference {
            key: Some(PREF_HIDE_PREMIUM_CHAPTERS.to_owned()),
            title: Some("Hide premium chapters".to_owned()),
            summary: Some("Hides the chapters that require a subscription to view".to_owned()),
            visible: true,
            enabled: true,
            current_value: Some(self.hide_premium()),
            default: true,
        }])
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if position == 0
            && let PrefValue::Bool(value) = value
            && let Ok(mut guard) = self.hide_premium.lock()
        {
            *guard = value;
        }
        self.preferences().await
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.list(&ListQuery {
            page,
            query: "",
            sort: filters::sort_label_index("popular"),
            ascending: false,
            status: "",
            kind: "",
            min_chapters: "",
        })
        .await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.list(&ListQuery {
            page,
            query: "",
            sort: filters::sort_label_index("latest"),
            ascending: false,
            status: "",
            kind: "",
            min_chapters: "",
        })
        .await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let sort = sort_selection(filters);
        let index = usize::try_from(sort.index).unwrap_or(0);
        let status = filters::value_at(filters::STATUSES, select_state(filters, 1)).to_owned();
        let kind = filters::value_at(filters::TYPES, select_state(filters, 2)).to_owned();
        let min_chapters = text_state(filters, 3);
        self.list(&ListQuery {
            page,
            query,
            sort: index,
            ascending: sort.ascending,
            status: &status,
            kind: &kind,
            min_chapters: &min_chapters,
        })
        .await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let url = Self::manga_url(&manga);
        let mut response = self.net.send(Request::get(url.clone())).await?;
        if !response.is_success() {
            let stripped = URL_RANDOM_PART
                .as_ref()
                .map_or_else(|| url.clone(), |re| re.replace(&url, "").into_owned());
            response = self.net.send(Request::get(stripped)).await?.success()?;
        }
        let document = Html::parse_document(&response.text());
        let mut url_holder = SManga::default();
        astro::extract_typed::<MangaUrlDto>(&document, &["publicUrl"])?
            .apply(&mut url_holder, BASE_URL);
        let random_slug = url_holder
            .memo
            .get("slug")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let updated = if fetch_details {
            let mut updated =
                astro::extract_typed::<MangaDetailsDto>(&document, &["title", "description"])?
                    .to_smanga_details();
            updated.url = url_holder.url;
            updated.memo = url_holder.memo;
            updated
        } else {
            manga
        };
        let chapters = if fetch_chapters {
            let hide_premium = self.hide_premium();
            let now = (self.now)();
            astro::extract_typed::<ChapterListDto>(&document, &["chapters"])?
                .chapters
                .unwrap_or_default()
                .iter()
                .filter(|chapter| !hide_premium || !chapter.is_locked(now))
                .map(|chapter| chapter.to_schapter(&random_slug, now))
                .collect()
        } else {
            chapters
        };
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
        let manga_url = manga.map(Self::manga_url);
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Self::chapter_url(chapter).map(Some))
            .collect::<Result<Vec<_>, SourceError>>()?;
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let url = Self::chapter_url(chapter)?;
        let response = self.net.send(Request::get(url)).await?.success()?;
        let document = Html::parse_document(&response.text());
        let pages = astro::extract_typed::<PageListDto>(&document, &["pages"])
            .map_or_else(|_| Vec::new(), |list| list.pages);
        Ok(pages
            .iter()
            .enumerate()
            .map(|(index, page)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(page_image_url(page)),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .filter(|url| !url.is_empty())
            .ok_or_else(|| SourceError::Other("missing image URL".to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<ProgressTx>,
    ) -> Result<Fetched, SourceError> {
        let raw = self.image_url(page).await?;
        let url: String = raw.split('#').next().unwrap_or(&raw).to_owned();
        let fetched = self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched();
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }
}

fn page_image_url(page: &PageDto) -> String {
    let Some(tiles) = page.tiles.as_ref().filter(|tiles| !tiles.is_empty()) else {
        return page.url.clone();
    };
    let data = serde_json::json!({
        "tileCols": page.tile_cols.unwrap_or(4),
        "tileRows": page.tile_rows.unwrap_or(5),
        "tiles": tiles,
    });
    match url::Url::parse(&page.url) {
        Ok(mut parsed) => {
            parsed.set_fragment(Some(&data.to_string()));
            parsed.into()
        }
        Err(_) => page.url.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn list_url_orders_parameters() {
        let url = list_url(&ListQuery {
            page: 2,
            query: "love",
            sort: 1,
            ascending: false,
            status: "",
            kind: "",
            min_chapters: "",
        });
        assert_eq!(
            url,
            "https://api.asurascans.com/api/series?offset=20&limit=20&search=love&sort=popular&order=desc"
        );
        let bare = list_url(&ListQuery {
            page: 1,
            query: "",
            sort: 0,
            ascending: true,
            status: "completed",
            kind: "manhwa",
            min_chapters: "10",
        });
        assert_eq!(
            bare,
            "https://api.asurascans.com/api/series?offset=0&limit=20&sort=latest&order=asc&status=completed&type=manhwa&min_chapters=10"
        );
    }

    #[test]
    fn manga_slugs_cover_old_and_new_urls() {
        assert_eq!(manga_slug("/series/abc/def"), "abc");
        assert_eq!(manga_slug("/comics/abc"), "abc");
        assert_eq!(manga_slug("/manga/123-abc/"), "abc");
        assert_eq!(manga_slug("abc/"), "abc");
    }

    #[test]
    fn chapter_url_needs_the_memo_slug() {
        let chapter = SChapter {
            url: "/series/s/chapter/103".to_owned(),
            ..SChapter::default()
        };
        assert!(Asurascans::chapter_url(&chapter).is_err());
    }

    #[test]
    fn tiled_pages_get_a_json_fragment() {
        let page = PageDto {
            url: "https://cdn/x.webp".to_owned(),
            tiles: Some(vec![0, 1]),
            tile_cols: Some(2),
            tile_rows: Some(1),
        };
        assert_eq!(
            page_image_url(&page),
            "https://cdn/x.webp#{%22tileCols%22:2,%22tileRows%22:1,%22tiles%22:[0,1]}"
        );
    }
}
