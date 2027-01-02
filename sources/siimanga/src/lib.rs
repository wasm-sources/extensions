mod dto;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request, Response};
use serde_json::Value;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::dto::{ChapterDto, ComicDto, ComicListDto, ErrorDto, PagesDto};
use ext_common::markdown::MarkdownDescription;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://siikomik.com";
const PREF_SHOW_LOCKED: &str = "pref_show_locked_chapters";
const MEMO_PATH: &str = "path";
const MEMO_MANGA_PATH: &str = "mangaPath";
const FILTER_HINT: &str = "Tap 'Reset' to load filters";

const STATUS_UNKNOWN: i32 = 0;
const STATUS_ONGOING: i32 = 1;
const STATUS_COMPLETED: i32 = 2;
const STATUS_ON_HIATUS: i32 = 6;

const SORTS: &[(&str, &str)] = &[
    ("Latest update", "latest"),
    ("Popular", "popular"),
    ("Rating", "rating"),
    ("Newly added", "new"),
    ("Title A-Z", "title"),
];

const STATUSES: &[(&str, &str)] = &[
    ("All", ""),
    ("Ongoing", "ONGOING"),
    ("Completed", "COMPLETED"),
    ("Hiatus", "HIATUS"),
];

const TYPES: &[(&str, &str)] = &[
    ("All", ""),
    ("Manga", "MANGA"),
    ("Manhwa", "MANHWA"),
    ("Manhua", "MANHUA"),
];

const OPEN_ACCESS: &[&str] = &["FREE", "OWNED", "MEMBERSHIP"];

pub struct Siimanga {
    info: SourceInfo,
    net: Net,
    now: Clock,
    show_locked: Mutex<bool>,
    resigned: Mutex<Option<ResignedPages>>,
}

struct ResignedPages {
    key: String,
    urls: Vec<Url>,
}

impl Siimanga {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: 4_762_501_899_936_439_936,
                name: "Siikomik".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("Siikomik ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            now,
            show_locked: Mutex::new(false),
            resigned: Mutex::new(None),
        }
    }

    fn show_locked(&self) -> bool {
        self.show_locked.lock().is_ok_and(|guard| *guard)
    }

    fn api_url() -> Result<Url, SourceError> {
        Url::parse(&format!("{BASE_URL}/api/v1"))
            .map_err(|error| SourceError::Other(error.to_string()))
    }

    fn comic_url(slug: &str) -> Result<Url, SourceError> {
        let mut url = Self::api_url()?;
        url.path_segments_mut()
            .map_err(|()| SourceError::Other("invalid api url".to_owned()))?
            .push("comic")
            .push(slug);
        Ok(url)
    }

    fn pages_url(slug: &str, chapter: &str) -> Result<Url, SourceError> {
        let mut url = Self::comic_url(slug)?;
        url.path_segments_mut()
            .map_err(|()| SourceError::Other("invalid api url".to_owned()))?
            .push(chapter)
            .push("pages");
        Ok(url)
    }

    fn xhr(url: &str) -> Request {
        Request::get(url)
            .header("Accept", "application/json")
            .header("X-Requested-With", "XMLHttpRequest")
    }

    fn xhr_from(url: &str, referer: &str) -> Request {
        Self::xhr(url).header("Referer", referer)
    }

    async fn read_json<T: serde::de::DeserializeOwned>(
        &self,
        request: Request,
    ) -> Result<T, SourceError> {
        let response = self.net.send(request).await?.success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("parse response: {error}")))
    }

    async fn comic_list(
        &self,
        page: i32,
        query: &str,
        sort: &str,
        status: &str,
        kind: &str,
        genres: &[String],
    ) -> Result<MangasPage, SourceError> {
        let mut url = Self::api_url()?;
        url.path_segments_mut()
            .map_err(|()| SourceError::Other("invalid api url".to_owned()))?
            .push("comic");
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair("limit", "50");
            pairs.append_pair("page", &page.to_string());
            if !query.trim().is_empty() {
                pairs.append_pair("q", query.trim());
            }
            for (param, value) in [("sort", sort), ("status", status), ("type", kind)] {
                if !value.is_empty() {
                    pairs.append_pair(param, value);
                }
            }
            for genre in genres {
                pairs.append_pair("genre", genre);
            }
        }
        let data: ComicListDto = self.read_json(Self::xhr(url.as_str())).await?;
        let mut mangas = Vec::with_capacity(data.items.len());
        for item in &data.items {
            mangas.push(to_smanga(item)?);
        }
        Ok(MangasPage {
            has_next_page: data.next_cursor.is_some(),
            mangas,
        })
    }

    async fn fetch_comic(&self, slug: &str) -> Result<ComicDto, SourceError> {
        self.read_json(Self::xhr(Self::comic_url(slug)?.as_str()))
            .await
    }

    async fn fetch_chapters(
        &self,
        slug: &str,
        manga_path: &str,
    ) -> Result<Vec<SChapter>, SourceError> {
        let mut url = Self::comic_url(slug)?;
        url.path_segments_mut()
            .map_err(|()| SourceError::Other("invalid api url".to_owned()))?
            .push("chapters");
        let referer = manga_url(manga_path)?;
        let list: crate::dto::ChapterListDto = self
            .read_json(Self::xhr_from(url.as_str(), &referer))
            .await?;
        let now = (self.now)();
        let show_locked = self.show_locked();
        Ok(list
            .items
            .iter()
            .filter(|item| show_locked || !is_locked(item, now))
            .map(|item| to_schapter(item, manga_path, now))
            .collect())
    }

    async fn chapter_page_response(&self, chapter: &SChapter) -> Result<Response, SourceError> {
        let manga_path = chapter_manga_path(chapter)?;
        let slug = slug_of_path(&manga_path)?;
        let url = Self::pages_url(&slug, &chapter.url)?;
        let request = Self::xhr_from(url.as_str(), &chapter_url(chapter)?);
        let response = self.net.send(request).await?;
        if response.is_success() {
            return Ok(response);
        }
        let code = response.code;
        let locked = code == 403
            && content_subtype_is_json(&response)
            && serde_json::from_slice::<ErrorDto>(&response.body)
                .ok()
                .and_then(|error| error.code)
                .is_some_and(|code| code == "CHAPTER_LOCKED");
        if locked {
            return Err(SourceError::Other(
                "Log in and unlock this chapter in WebView".to_owned(),
            ));
        }
        Err(SourceError::Http { code })
    }

    async fn resign_url(&self, key: &str, expired: &Url) -> Result<Option<Url>, SourceError> {
        let (slug, chapter) = key.split_once('/').unwrap_or((key, ""));
        if chapter.is_empty() {
            let comic = self.fetch_comic(slug).await?;
            return comic
                .cover_url()
                .map(|url| Url::parse(url).map_err(|error| SourceError::Other(error.to_string())))
                .transpose();
        }
        if let Some(cached) = self.cached_resignation(key, expired) {
            return Ok(Some(cached));
        }
        let urls: Vec<Url> = {
            let pages: PagesDto = self
                .read_json(Self::xhr(Self::pages_url(slug, chapter)?.as_str()))
                .await?;
            pages
                .pages
                .iter()
                .map(|page| {
                    Url::parse(&page.url).map_err(|error| SourceError::Other(error.to_string()))
                })
                .collect::<Result<Vec<_>, _>>()?
        };
        if let Ok(mut guard) = self.resigned.lock() {
            *guard = Some(ResignedPages {
                key: key.to_owned(),
                urls: urls.clone(),
            });
        }
        Ok(urls.into_iter().find(|url| url.path() == expired.path()))
    }

    fn cached_resignation(&self, key: &str, expired: &Url) -> Option<Url> {
        let guard = self.resigned.lock().ok()?;
        let cached = guard.as_ref()?;
        if cached.key != key {
            return None;
        }
        let result = cached
            .urls
            .iter()
            .find(|url| url.path() == expired.path())
            .filter(|url| url.query() != expired.query() && is_signed(url, (self.now)()))
            .cloned();
        drop(guard);
        result
    }
}

fn slug_of_path(manga_path: &str) -> Result<String, SourceError> {
    let base = Url::parse(BASE_URL).map_err(|error| SourceError::Other(error.to_string()))?;
    let url = base
        .join(manga_path)
        .map_err(|error| SourceError::Other(error.to_string()))?;
    url.path_segments()
        .and_then(|mut segments| segments.rfind(|segment| !segment.is_empty()))
        .map(str::to_owned)
        .ok_or_else(|| SourceError::Other("Could not find the comic slug".to_owned()))
}

fn chapter_manga_path(chapter: &SChapter) -> Result<String, SourceError> {
    chapter
        .memo
        .get(MEMO_MANGA_PATH)
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| SourceError::Other("Refresh the chapter list".to_owned()))
}

fn manga_path(manga: &SManga) -> String {
    manga
        .memo
        .get(MEMO_PATH)
        .and_then(Value::as_str)
        .map_or_else(|| manga.url.clone(), str::to_owned)
}

fn manga_url(path: &str) -> Result<String, SourceError> {
    let base = Url::parse(BASE_URL).map_err(|error| SourceError::Other(error.to_string()))?;
    base.join(path)
        .map(|url| url.to_string())
        .map_err(|error| SourceError::Other(error.to_string()))
}

fn chapter_url(chapter: &SChapter) -> Result<String, SourceError> {
    let manga_path = chapter_manga_path(chapter)?;
    let path = manga_path.trim_end_matches('/');
    Ok(format!(
        "{BASE_URL}{path}/{}/",
        chapter.url.trim_matches('/')
    ))
}

fn instant_ms(date: &str) -> i64 {
    chrono::DateTime::parse_from_rfc3339(date).map_or(0, |value| value.timestamp_millis())
}

fn is_signed(url: &Url, now: i64) -> bool {
    url.query_pairs()
        .find(|(key, _)| key == "exp")
        .and_then(|(_, value)| value.parse::<i64>().ok())
        .is_some_and(|expires| expires.saturating_mul(1000) > now)
}

fn content_subtype_is_json(response: &Response) -> bool {
    response.header("content-type").is_some_and(|value| {
        value
            .split(';')
            .next()
            .and_then(|mime| mime.split('/').nth(1))
            .is_some_and(|subtype| subtype.trim().eq_ignore_ascii_case("json"))
    })
}

fn capitalise(value: &str) -> String {
    let mut chars = value.chars();
    chars.next().map_or_else(String::new, |first| {
        first.to_uppercase().collect::<String>() + chars.as_str()
    })
}

fn status_of(status: Option<&str>) -> i32 {
    match status {
        Some("ONGOING") => STATUS_ONGOING,
        Some("COMPLETED") => STATUS_COMPLETED,
        Some("HIATUS") => STATUS_ON_HIATUS,
        _ => STATUS_UNKNOWN,
    }
}

fn cover_url(comic: &ComicDto) -> Result<Option<String>, SourceError> {
    let Some(raw) = comic.cover_url() else {
        return Ok(None);
    };
    let mut url = Url::parse(raw).map_err(|error| SourceError::Other(error.to_string()))?;
    url.set_fragment(Some(&comic.slug));
    Ok(Some(url.to_string()))
}

fn genre_of(comic: &ComicDto) -> Vec<String> {
    let mut labels: Vec<String> = comic
        .comic_type
        .as_ref()
        .map(|kind| capitalise(&kind.to_lowercase()))
        .into_iter()
        .collect();
    labels.extend(comic.genres.iter().cloned());
    let mut seen = std::collections::HashSet::new();
    let labels: Vec<String> = labels
        .into_iter()
        .filter(|label| seen.insert(label.clone()))
        .collect();
    labels
}

fn to_smanga(comic: &ComicDto) -> Result<SManga, SourceError> {
    Ok(SManga {
        url: format!("/komik/{}/", comic.slug),
        title: Some(comic.title.clone()),
        thumbnail_url: cover_url(comic)?,
        genres: genre_of(comic),
        original_language: comic
            .comic_type
            .as_deref()
            .and_then(ext_common::metadata::comic_type_language)
            .map(str::to_owned),
        status: status_of(comic.status.as_deref()),
        ..SManga::default()
    })
}

fn is_locked(chapter: &ChapterDto, now: i64) -> bool {
    let open = chapter
        .access
        .as_deref()
        .is_some_and(|access| OPEN_ACCESS.contains(&access));
    !open
        && chapter
            .free_at
            .as_deref()
            .is_none_or(|date| instant_ms(date) > now)
        && (chapter.locked || chapter.price > 0)
}

fn to_schapter(chapter: &ChapterDto, manga_path: &str, now: i64) -> SChapter {
    let mut name = chapter.name.clone();
    if let Some(title) = chapter
        .title
        .as_deref()
        .filter(|title| !title.trim().is_empty())
    {
        name.push_str(" - ");
        name.push_str(title);
    }
    let mut memo = serde_json::Map::new();
    memo.insert(
        MEMO_MANGA_PATH.to_owned(),
        Value::from(manga_path.to_owned()),
    );
    SChapter {
        url: chapter.slug.clone(),
        name,
        number: Some(chapter.number.to_string()),
        content_access: if is_locked(chapter, now) {
            ext_common::api::ContentAccess::Locked
        } else {
            ext_common::api::ContentAccess::Open
        },
        #[expect(
            clippy::as_conversions,
            clippy::cast_possible_truncation,
            reason = "The legacy chapter_number field requires f32 alongside the full precision number"
        )]
        chapter_number: chapter.number as f32,
        date_upload: chapter.published_at.as_deref().map_or(0, instant_ms),
        memo,
        ..SChapter::default()
    }
}

fn apply_details(comic: &ComicDto, manga: &mut SManga) -> Result<(), SourceError> {
    manga.title = Some(comic.title.clone());
    manga.thumbnail_url = cover_url(comic)?;
    manga.genres = genre_of(comic);
    manga.status = status_of(comic.status.as_deref());
    let base = Url::parse(BASE_URL).map_err(|error| SourceError::Other(error.to_string()))?;
    let mut builder = MarkdownDescription::default();

    if let Some(s) = &comic.synopsis {
        builder.description_html(s, base.as_str(), false);
    }

    manga.alt_titles.clone_from(&comic.alternative_titles);
    manga.original_language = comic
        .comic_type
        .as_deref()
        .and_then(ext_common::metadata::comic_type_language)
        .map(str::to_owned);
    manga.rating = comic
        .rating_avg
        .filter(|_| comic.rating_count > 0)
        .and_then(|v| ext_common::metadata::rating_from_scale(v, 5., Some(comic.rating_count)));
    manga.description = builder.build();
    Ok(())
}

fn selected(
    pairs: &[(&'static str, &'static str)],
    changes: &[FilterChange],
    at: usize,
    default: usize,
) -> &'static str {
    let state = changes
        .iter()
        .find(|change| usize::try_from(change.position).ok() == Some(at))
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .filter(|state| *state < pairs.len())
        .unwrap_or(default);
    pairs.get(state).map_or("", |pair| pair.1)
}

#[async_trait]
impl Source for Siimanga {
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
            Filter::Select {
                name: "Status".to_owned(),
                values: STATUSES
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Select {
                name: "Type".to_owned(),
                values: TYPES.iter().map(|(label, _)| (*label).to_owned()).collect(),
                default: 0,
            },
            Filter::Separator {
                name: String::new(),
            },
            Filter::Header {
                name: FILTER_HINT.to_owned(),
            },
        ])
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(vec![Preference::SwitchPreference {
            key: Some(PREF_SHOW_LOCKED.to_owned()),
            title: Some("Show locked chapters".to_owned()),
            summary: Some(
                "Coin chapters, readable after logging in and unlocking them on the site in WebView"
                    .to_owned(),
            ),
            visible: true,
            enabled: true,
            current_value: Some(self.show_locked()),
            default: false,
        }])
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if position == 0
            && let PrefValue::Bool(show) = value
            && let Ok(mut guard) = self.show_locked.lock()
        {
            *guard = show;
        }
        self.preferences().await
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.comic_list(page, "", "popular", "", "", &[]).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.comic_list(page, "", "latest", "", "", &[]).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let sort = selected(SORTS, filters, 0, 1);
        let status = selected(STATUSES, filters, 1, 0);
        let kind = selected(TYPES, filters, 2, 0);
        self.comic_list(page, query, sort, status, kind, &[]).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let path = manga_path(&manga);
        let slug = slug_of_path(&path)?;
        let mut updated_manga = manga;
        if fetch_details {
            let comic = self.fetch_comic(&slug).await?;
            apply_details(&comic, &mut updated_manga)?;
        }
        let updated_chapters = if fetch_chapters {
            self.fetch_chapters(&slug, &path).await?
        } else {
            chapters
        };
        if fetch_details {
            updated_manga.initialized = true;
        }
        Ok(MangaUpdate {
            manga: updated_manga,
            chapters: updated_chapters,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga
            .map(|manga| manga_url(&manga_path(manga)))
            .transpose()?;
        let chapter_urls = chapters
            .iter()
            .map(|chapter| chapter_url(chapter).map(Some))
            .collect::<Result<Vec<_>, _>>()?;
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let manga_path = chapter_manga_path(chapter)?;
        let slug = slug_of_path(&manga_path)?;
        let response = self.chapter_page_response(chapter).await?;
        let pages: PagesDto = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("parse pages: {error}")))?;
        let mut out = Vec::with_capacity(pages.pages.len());
        for (index, page) in pages.pages.iter().enumerate() {
            let mut image_url =
                Url::parse(&page.url).map_err(|error| SourceError::Other(error.to_string()))?;
            image_url.set_fragment(Some(&format!("{slug}/{}", chapter.url)));
            out.push(Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image_url.to_string()),
                music_key: None,
            });
        }
        Ok(out)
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
        let url = self.image_url(page).await?;
        let fetched = self.fetch_signed(&url).await?;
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
}

impl Siimanga {
    async fn fetch_signed(&self, url: &str) -> Result<Fetched, SourceError> {
        let response = self.net.send(Request::get(url)).await?;
        if response.code != 403 {
            return Ok(response.success()?.into_fetched());
        }
        let parsed = Url::parse(url).map_err(|error| SourceError::Other(error.to_string()))?;
        let Some(key) = parsed.fragment() else {
            return Err(SourceError::Http { code: 403 });
        };
        let resigned = self
            .resign_url(key, &parsed)
            .await?
            .ok_or(SourceError::Io {
                host_unreachable: false,
            })?;
        Ok(self
            .net
            .send(Request::get(resigned.as_str()))
            .await?
            .success()?
            .into_fetched())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_manga_paths_and_chapter_urls() {
        let path = "/komik/tears-on-a-withered-flower/";
        assert_eq!(
            manga_url(path).ok().as_deref(),
            Some("https://siikomik.com/komik/tears-on-a-withered-flower/")
        );
        assert_eq!(
            slug_of_path(path).ok().as_deref(),
            Some("tears-on-a-withered-flower")
        );
        let mut memo = serde_json::Map::new();
        memo.insert(MEMO_MANGA_PATH.to_owned(), Value::from(path.to_owned()));
        let chapter = SChapter {
            url: "chapter-128".to_owned(),
            memo,
            ..SChapter::default()
        };
        assert_eq!(
            chapter_url(&chapter).ok().as_deref(),
            Some("https://siikomik.com/komik/tears-on-a-withered-flower/chapter-128/")
        );
    }

    #[test]
    fn capitalises_types_and_drops_duplicate_genres() {
        let comic = ComicDto {
            slug: "serena".to_owned(),
            title: "Serena".to_owned(),
            cover: None,
            comic_type: Some("MANHWA".to_owned()),
            status: Some("ONGOING".to_owned()),
            genres: vec!["Manhwa".to_owned(), "Romance".to_owned()],
            synopsis: None,
            alternative_titles: Vec::new(),
            rating_avg: None,
            rating_count: 0,
        };
        assert_eq!(genre_of(&comic), ["Manhwa", "Romance"]);
        assert_eq!(status_of(comic.status.as_deref()), STATUS_ONGOING);
    }

    #[test]
    fn reads_the_recorded_filter_positions() {
        let change = |position: i32, state: i32| FilterChange {
            position,
            select_state: Some(state),
            ..FilterChange::default()
        };
        assert_eq!(selected(SORTS, &[change(0, 4)], 0, 1), "title");
        assert_eq!(selected(STATUSES, &[], 1, 0), "");
        assert_eq!(selected(TYPES, &[change(2, 2)], 2, 0), "MANHWA");
        assert_eq!(selected(SORTS, &[], 0, 1), "popular");
    }
}

#[cfg(target_arch = "wasm32")]
mod wasm;
