#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use chrono::{FixedOffset, NaiveDate, TimeZone};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference,
    ResolvedResource, SChapter, SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html, Selector};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://comic.naver.com";
const MOBILE_URL: &str = "https://m.comic.naver.com";
const SOURCE_ID: i64 = 1_311_262_507_446_028_482;
const SEOUL_OFFSET_SECONDS: i32 = 9 * 3600;
const SUBTYPE: &str = "webtoon";

pub struct NaverComic {
    info: SourceInfo,
    net: Net,
    now: Clock,
}

#[derive(Deserialize)]
struct PageInfo {
    #[serde(rename = "nextPage")]
    next_page: i64,
}

#[derive(Deserialize)]
struct Author {
    name: String,
}

#[derive(Deserialize)]
struct Manga {
    #[serde(rename = "thumbnailUrl")]
    thumbnail_url: String,
    #[serde(rename = "titleName")]
    title_name: String,
    #[serde(rename = "titleId")]
    title_id: i64,
    #[serde(default)]
    finished: bool,
    #[serde(default)]
    rest: bool,
    #[serde(rename = "communityArtists", default)]
    community_artists: Vec<Author>,
    #[serde(default)]
    synopsis: String,
}

#[derive(Deserialize)]
struct ApiMangaSearchResponse {
    #[serde(rename = "pageInfo")]
    page_info: PageInfo,
    #[serde(rename = "searchList")]
    search_list: Vec<Manga>,
}

#[derive(Deserialize)]
struct ApiMangaChapterListResponse {
    #[serde(rename = "pageInfo")]
    page_info: PageInfo,
    #[serde(rename = "titleId")]
    title_id: i64,
    #[serde(rename = "articleList")]
    article_list: Vec<MangaChapter>,
}

#[derive(Deserialize)]
struct MangaChapter {
    #[serde(rename = "serviceDateDescription")]
    service_date_description: String,
    subtitle: String,
    no: i64,
    #[serde(default)]
    bgm: bool,
}

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn jsoup_text(el: ElementRef<'_>) -> String {
    let raw: String = el.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn abs_url(base: &Url, el: ElementRef<'_>, attr: &str) -> String {
    match el.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).map_or_default(Into::into),
        _ => String::new(),
    }
}

fn base_url(doc: &Html, response_url: &str) -> Result<Url, SourceError> {
    let parsed = Url::parse(response_url)
        .map_err(|error| SourceError::Other(format!("invalid url {response_url}: {error}")))?;
    if let Ok(sel) = Selector::parse("base[href]")
        && let Some(el) = doc.select(&sel).next()
        && let Some(href) = el.attr("href").map(str::trim)
        && !href.is_empty()
        && let Ok(joined) = parsed.join(href)
    {
        return Ok(joined);
    }
    Ok(parsed)
}

fn without_domain(raw: &str) -> String {
    Url::parse(raw).map_or_else(
        |_| raw.to_owned(),
        |parsed| {
            let mut out = parsed.path().to_owned();
            if let Some(query) = parsed.query() {
                out.push('?');
                out.push_str(query);
            }
            if let Some(fragment) = parsed.fragment() {
                out.push('#');
                out.push_str(fragment);
            }
            out
        },
    )
}

fn parse_chapter_date(text: &str, now_ms: i64) -> i64 {
    if text.contains(':') {
        return now_ms;
    }
    let Ok(date) = NaiveDate::parse_from_str(text.trim(), "%y.%m.%d") else {
        return 0;
    };
    let Some(naive) = date.and_hms_opt(0, 0, 0) else {
        return 0;
    };
    let Some(offset) = FixedOffset::east_opt(SEOUL_OFFSET_SECONDS) else {
        return 0;
    };
    offset
        .from_local_datetime(&naive)
        .single()
        .map_or(0, |datetime| datetime.timestamp_millis())
}

impl Manga {
    fn to_manga(&self, subtype: &str) -> SManga {
        let authors: Vec<&str> = self
            .community_artists
            .iter()
            .map(|author| author.name.as_str())
            .collect();
        let status = if self.rest {
            6
        } else if self.finished {
            2
        } else {
            1
        };
        SManga {
            url: format!("/{subtype}/list?titleId={}", self.title_id),
            title: Some(self.title_name.clone()),
            thumbnail_url: Some(self.thumbnail_url.clone()),
            description: Some(self.synopsis.clone()),
            author: Some(authors.join(", ")),
            status,
            ..SManga::default()
        }
    }
}

impl MangaChapter {
    fn to_chapter(&self, subtype: &str, title_id: i64, now_ms: i64) -> SChapter {
        #[expect(
            clippy::as_conversions,
            clippy::cast_precision_loss,
            reason = "SChapter.chapter_number is f32 (ADR-010)"
        )]
        let chapter_number = self.no as f32;
        SChapter {
            url: format!("/{subtype}/detail?titleId={title_id}&no={}", self.no),
            name: if self.bgm {
                format!("{} ♫", self.subtitle)
            } else {
                self.subtitle.clone()
            },
            number: Some(self.no.to_string()),
            chapter_number,
            date_upload: parse_chapter_date(&self.service_date_description, now_ms),
            has_music: self.bgm,
            ..SChapter::default()
        }
    }
}

fn parse_naver_title_id(raw: &str) -> Option<String> {
    let parsed = Url::parse(raw).ok()?;
    let host = parsed.host_str()?;
    let base_host = Url::parse(BASE_URL).ok()?.host_str()?.to_owned();
    if host.strip_prefix("m.").unwrap_or(host) != base_host {
        return None;
    }
    if parsed.path_segments()?.next() != Some(SUBTYPE) {
        return None;
    }
    let tid = parsed
        .query_pairs()
        .find(|(k, _)| k == "titleId")
        .map(|(_, v)| v.into_owned())?;
    tid.parse::<i64>().ok()?;
    Some(tid)
}

fn title_id(url: &str) -> String {
    url.split_once("titleId=")
        .map_or(url, |(_, rest)| rest)
        .split('&')
        .next()
        .unwrap_or_default()
        .to_owned()
}

impl NaverComic {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Naver Webtoon".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Naver Webtoon ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            now,
        }
    }

    async fn read<T: DeserializeOwned>(&self, url: &str) -> Result<T, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))
    }

    async fn get_doc(&self, url: String) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = base_url(&doc, &response.url)?;
        Ok((doc, base))
    }

    async fn fetch_weekday(&self, sort: &str) -> Result<MangasPage, SourceError> {
        let (doc, base) = self
            .get_doc(format!("{MOBILE_URL}/{SUBTYPE}/weekday?sort={sort}"))
            .await?;
        let items = selector(".list_toon > [class='item ']")?;
        let author_sel = selector("span.author")?;
        let mut mangas = Vec::new();
        for item in doc.select(&items) {
            let Some(link) = item
                .select(&selector("a")?)
                .next()
                .map(|link| abs_url(&base, link, "href"))
            else {
                continue;
            };
            let Some(title) = item.select(&selector("strong")?).next().map(jsoup_text) else {
                continue;
            };
            let author = item
                .select(&author_sel)
                .next()
                .map(jsoup_text)
                .map_or_else(String::new, |text| {
                    text.split(" / ").collect::<Vec<_>>().join(", ")
                });
            mangas.push(SManga {
                url: without_domain(&link),
                title: Some(title),
                thumbnail_url: item
                    .select(&selector("img")?)
                    .next()
                    .map(|img| abs_url(&base, img, "src")),
                author: Some(author),
                ..SManga::default()
            });
        }
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn fetch_chapter_list(&self, title: &str) -> Result<Vec<SChapter>, SourceError> {
        let now_ms = (self.now)();
        let mut chapters = Vec::new();
        let mut page: i64 = 1;
        loop {
            let url = format!("{BASE_URL}/api/article/list?titleId={title}&page={page}");
            let parsed: ApiMangaChapterListResponse = self.read(&url).await?;
            chapters.extend(
                parsed
                    .article_list
                    .iter()
                    .map(|chapter| chapter.to_chapter(SUBTYPE, parsed.title_id, now_ms)),
            );
            if parsed.page_info.next_page == 0 {
                break;
            }
            page = parsed.page_info.next_page;
        }
        Ok(chapters)
    }
}

#[async_trait]
impl Source for NaverComic {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(Vec::new())
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        self.fetch_weekday("ALL_READER").await
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        self.fetch_weekday("UPDATE").await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let url = format!("{BASE_URL}/api/search/{SUBTYPE}?keyword={query}&page={page}");
        let parsed: ApiMangaSearchResponse = self.read(&url).await?;
        Ok(MangasPage {
            mangas: parsed
                .search_list
                .iter()
                .map(|manga| manga.to_manga(SUBTYPE))
                .collect(),
            has_next_page: parsed.page_info.next_page != 0,
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let title = Url::parse(BASE_URL)
            .and_then(|base| base.join(&manga.url))
            .map_err(|error| SourceError::Other(error.to_string()))?
            .query_pairs()
            .find(|(key, _)| key == "titleId")
            .map(|(_, value)| value.into_owned())
            .ok_or_else(|| SourceError::Other("missing titleId".to_owned()))?;
        let updated = if fetch_details {
            let url = format!("{BASE_URL}/api/article/list/info?titleId={title}");
            let parsed: Manga = self.read(&url).await?;
            let mut details = parsed.to_manga(SUBTYPE);
            details.url.clone_from(&manga.url);
            details
        } else {
            manga.clone()
        };
        let chapters = if fetch_chapters {
            self.fetch_chapter_list(&title).await?
        } else {
            chapters
        };
        let mut updated = updated;
        updated.initialized = true;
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
        let manga_url = manga.map(|manga| {
            format!(
                "{BASE_URL}/{}/list?titleId={}",
                SUBTYPE,
                title_id(&manga.url)
            )
        });
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, base) = self.get_doc(format!("{BASE_URL}{}", chapter.url)).await?;
        let mut urls: Vec<String> = doc
            .select(&selector(".wt_viewer img")?)
            .map(|img| {
                let source = abs_url(&base, img, "src");
                if source.is_empty() {
                    img.attr("src").unwrap_or_default().to_owned()
                } else {
                    source
                }
            })
            .collect();
        if urls.is_empty() {
            urls = doc
                .select(&selector(".toon_view_lst img.toon_image")?)
                .map(|img| {
                    let source = abs_url(&base, img, "data-src");
                    if source.is_empty() {
                        abs_url(&base, img, "src")
                    } else {
                        source
                    }
                })
                .collect();
        }
        let music = doc
            .select(&selector("audio#bgmPlayer source[src]")?)
            .next()
            .map(|el| abs_url(&base, el, "src"))
            .filter(|url| !url.is_empty());
        Ok(urls
            .into_iter()
            .enumerate()
            .map(|(index, url)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(url),
                music_key: music.clone(),
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| SourceError::Other("Missing image URL".to_owned()))
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = match &page.image_url {
            Some(url) if !url.is_empty() => url.clone(),
            _ => self.image_url(page).await?,
        };
        let fetched = self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched();
        if let Some(tx) = progress {
            let _progress_sent = tx.send(100).await;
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
    async fn fetch_music(&self, page: &Page) -> Result<Fetched, SourceError> {
        let url = page
            .music_key
            .as_deref()
            .filter(|u| !u.is_empty())
            .ok_or(SourceError::NotFound)?;
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }

    async fn is_resolvable(&self, url: &str) -> Result<bool, SourceError> {
        Ok(parse_naver_title_id(url).is_some())
    }

    async fn resolve(&self, url: &str) -> Result<ResolvedResource, SourceError> {
        let title_id = parse_naver_title_id(url).ok_or(SourceError::NotFound)?;
        let api_url = format!("{BASE_URL}/api/article/list/info?titleId={title_id}");
        let parsed: Manga = self.read(&api_url).await?;
        let mut manga = parsed.to_manga(SUBTYPE);
        manga.initialized = true;
        Ok(ResolvedResource::Manga {
            manga,
            chapter: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_title_id_like_kotlin() {
        assert_eq!(title_id("/webtoon/list?titleId=855893&week=mon"), "855893");
        assert_eq!(title_id("/webtoon/list?titleId=855893"), "855893");
        assert_eq!(title_id("/webtoon/zzzz-missing"), "/webtoon/zzzz-missing");
    }

    #[test]
    fn strips_the_host_from_absolute_urls() {
        assert_eq!(
            without_domain("https://m.comic.naver.com/webtoon/list?titleId=1&week=mon"),
            "/webtoon/list?titleId=1&week=mon"
        );
        assert_eq!(
            without_domain("/webtoon/list?titleId=1"),
            "/webtoon/list?titleId=1"
        );
    }

    #[test]
    fn parses_dates_in_seoul_time() {
        assert_eq!(parse_chapter_date("24.01.01", 0), 1_704_034_800_000);
        assert_eq!(parse_chapter_date("24.01.01 12:00", 42), 42);
        assert_eq!(parse_chapter_date("nonsense", 0), 0);
    }

    #[test]
    fn maps_status_flags() {
        let manga: Manga = serde_json::from_str(
            r#"{"thumbnailUrl":"t","titleName":"n","titleId":1,"finished":true,"synopsis":"s","communityArtists":[{"name":"A"},{"name":"B"}]}"#,
        )
        .expect("manga");
        let converted = manga.to_manga("webtoon");
        assert_eq!(converted.status, 2);
        assert_eq!(converted.url, "/webtoon/list?titleId=1");
        assert_eq!(converted.author.as_deref(), Some("A, B"));
        assert_eq!(converted.description.as_deref(), Some("s"));
    }
}
