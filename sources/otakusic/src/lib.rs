#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use chrono::{FixedOffset, NaiveDateTime, TimeZone, Utc};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html, Node, Selector};
use serde::Deserialize;
use serde_json::Value;
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://otakusic.com";
const SOURCE_ID: i64 = 4_694_155_353_004_433_186;
const FILTER_HINT: &str = "Tap 'Reset' to load filters";
const PREF_OVERRIDE_BASE_URL: &str = "overrideBaseUrl";
const CUSTOM_URL_TITLE: &str = "Tên miền tự chọn";
const CUSTOM_URL_DIALOG_MESSAGE: &str = "Bỏ trống để sử dụng giá trị mặc định";
const CHAPTER_URL_PREFIX: &str = "/api/chapter/";
const DATE_FORMAT_HINT: &str = "%Y-%m-%d %H:%M:%S";
const HO_CHI_MINH_OFFSET_SECONDS: i32 = 7 * 60 * 60;

const STATUS_UNKNOWN: i32 = 0;
const STATUS_ONGOING: i32 = 1;
const STATUS_COMPLETED: i32 = 2;

const SORT_VALUES: &[&str] = &["Mới cập nhật", "Lượt xem", "Tên A-Z"];
const STATUS_VALUES: &[&str] = &["Tất cả", "Đang tiến hành", "Đã hoàn thành"];

#[derive(Clone)]
struct GenreOption {
    name: String,
    value: String,
}

pub struct Otakusic {
    info: SourceInfo,
    net: Net,
    genres: Mutex<Option<Vec<GenreOption>>>,
    base_url_override: Mutex<Option<String>>,
}

impl Otakusic {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Otakusic".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("Otakusic ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            genres: Mutex::new(None),
            base_url_override: Mutex::new(None),
        }
    }

    fn current_base_url(&self) -> String {
        self.base_url_override
            .lock()
            .ok()
            .and_then(|guard| guard.clone())
            .unwrap_or_else(|| BASE_URL.to_owned())
    }

    fn image_base_url(&self) -> String {
        self.current_base_url().replace("://", "://img.")
    }

    fn cached_genres(&self) -> Option<Vec<GenreOption>> {
        self.genres.lock().ok().and_then(|guard| guard.clone())
    }

    async fn load_genres(&self) -> Result<Vec<GenreOption>, SourceError> {
        let (doc, _) = self
            .get_doc(&format!("{}/tim-kiem", self.current_base_url()))
            .await?;
        let input_sel = selector("input[name=category]")?;
        let mut genres: Vec<GenreOption> = Vec::new();
        for input in doc.select(&input_sel) {
            let value = input.attr("value").unwrap_or_default();
            if value.is_empty() {
                continue;
            }
            let name = input
                .parent()
                .and_then(ElementRef::wrap)
                .map_or_else(String::new, jsoup_text);
            if name.is_empty() || genres.iter().any(|genre| genre.value == value) {
                continue;
            }
            genres.push(GenreOption {
                name,
                value: value.to_owned(),
            });
        }
        if let Ok(mut guard) = self.genres.lock() {
            *guard = Some(genres.clone());
        }
        Ok(genres)
    }

    async fn get_doc(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let base = Url::parse(&response.url).map_err(|error| {
            SourceError::Other(format!("invalid url {}: {error}", response.url))
        })?;
        Ok((Html::parse_document(&response.text()), base))
    }

    fn api_request(url: &str) -> Request {
        Request::get(url)
            .header("X-Requested-With", "XMLHttpRequest")
            .header("Accept", "application/json")
    }

    async fn get_json<T: serde::de::DeserializeOwned>(
        &self,
        request: Request,
    ) -> Result<T, SourceError> {
        let response = self.net.send(request).await?.success()?;
        serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("invalid JSON: {error}")))
    }

    fn search_url(&self, page: i32) -> Result<Url, SourceError> {
        let mut url = Url::parse(&format!("{}/tim-kiem", self.current_base_url()))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        url.query_pairs_mut().append_pair("page", &page.to_string());
        Ok(url)
    }

    async fn manga_list(&self, url: Url) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.get_doc(url.as_str()).await?;
        manga_list(&doc, &base)
    }

    async fn translator_names(
        &self,
        mut names: Vec<String>,
        id: Option<String>,
    ) -> Result<Vec<String>, SourceError> {
        if names.is_empty()
            && let Some(id) = id
        {
            let Ok(data) = self
                .get_json::<Value>(Self::api_request(&format!(
                    "{}/api/v1/user/translator/{id}",
                    self.current_base_url()
                )))
                .await
            else {
                return Ok(names);
            };
            if let Some(name) = data.pointer("/data/fullname").and_then(Value::as_str) {
                names.push(name.to_owned());
            }
        }
        Ok(names)
    }
    async fn chapter_list(
        &self,
        manga: &SManga,
        teams: &[String],
    ) -> Result<Vec<SChapter>, SourceError> {
        let Some(slug) = manga_slug(&self.current_base_url(), &manga.url) else {
            return Ok(Vec::new());
        };
        let response: ChaptersResponse = self
            .get_json(Self::api_request(&format!(
                "{}/api/v1/manga/chapters/{slug}",
                self.current_base_url()
            )))
            .await?;
        Ok(response
            .data
            .iter()
            .filter(|chapter| chapter.status.as_deref() != Some("inactive"))
            .map(|chapter| SChapter {
                url: format!(
                    "{CHAPTER_URL_PREFIX}{slug}/{}/{}",
                    chapter.chapter_original_slug, chapter.chapter_slug
                ),
                name: {
                    let num = chapter.chapter_name();
                    let num = num.trim();
                    match chapter
                        .chapter_title
                        .as_deref()
                        .map(str::trim)
                        .filter(|t| !t.is_empty())
                    {
                        Some(title) => format!("Chương {num}: {title}"),
                        None => format!("Chương {num}"),
                    }
                },
                scanlators: teams.to_vec(),
                content_access: if chapter.is_locked {
                    ext_common::api::ContentAccess::Locked
                } else {
                    ext_common::api::ContentAccess::Open
                },
                date_upload: parse_date(
                    chapter
                        .public_at
                        .as_deref()
                        .or(chapter.updated_at.as_deref()),
                ),
                ..SChapter::default()
            })
            .collect())
    }

    fn manga_url(&self, manga: &SManga) -> String {
        format!("{}{}", self.current_base_url(), manga.url)
    }

    fn chapter_web_url(&self, chapter: &SChapter) -> String {
        let parts = self.chapter_segments(&chapter.url);
        match (parts.first(), parts.get(2)) {
            (Some(manga), Some(chapter_slug)) => format!(
                "{}/doc-truyen/{manga}/{chapter_slug}",
                self.current_base_url()
            ),
            _ => format!("{}{}", self.current_base_url(), chapter.url),
        }
    }

    fn chapter_segments(&self, chapter_url: &str) -> Vec<String> {
        let full = format!("{}{chapter_url}", self.current_base_url());
        let Ok(url) = Url::parse(&full) else {
            return Vec::new();
        };
        url.path_segments()
            .map_or_default(|segments| segments.skip(2).map(str::to_owned).collect())
    }

    async fn get_manga_by_url(&self, url: &Url) -> Result<Option<SManga>, SourceError> {
        let base = Url::parse(&self.current_base_url())
            .map_err(|error| SourceError::Other(error.to_string()))?;
        if url.host_str() != base.host_str() {
            return Ok(None);
        }
        let segments: Vec<&str> = url.path_segments().map_or_default(Iterator::collect);
        let slug = match segments.first().copied() {
            Some("chi-tiet" | "doc-truyen") => segments.get(1).copied(),
            _ => None,
        };
        let Some(slug) = slug.filter(|slug| !slug.is_empty()) else {
            return Ok(None);
        };
        let manga = SManga {
            url: format!("/chi-tiet/{slug}"),
            ..SManga::default()
        };
        let (mut details, names, id) = {
            let (doc, base) = self.get_doc(&self.manga_url(&manga)).await?;
            let (names, id) = translators(&doc)?;
            (parse_details(&doc, &base, &manga.url)?, names, id)
        };
        add_teams(&mut details, &self.translator_names(names, id).await?);
        details.url.clone_from(&manga.url);
        details.initialized = true;
        Ok(Some(details))
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }

    fn build_preferences(&self) -> Vec<Preference> {
        let current = self.current_base_url();
        vec![Preference::EditTextPreference {
            key: Some(PREF_OVERRIDE_BASE_URL.to_owned()),
            title: Some(CUSTOM_URL_TITLE.to_owned()),
            summary: Some(current.clone()),
            visible: true,
            enabled: true,
            current_value: Some(current),
            default: Some(BASE_URL.to_owned()),
            dialog_title: Some(CUSTOM_URL_TITLE.to_owned()),
            dialog_message: Some(CUSTOM_URL_DIALOG_MESSAGE.to_owned()),
            text: None,
        }]
    }
}

fn manga_slug(base_url: &str, manga_url: &str) -> Option<String> {
    let url = Url::parse(&format!("{base_url}{manga_url}")).ok()?;
    url.path_segments()?
        .nth(1)
        .filter(|slug| !slug.is_empty())
        .map(str::to_owned)
}

fn parse_date(raw: Option<&str>) -> i64 {
    let Some(raw) = raw else {
        return 0;
    };
    let Ok(date) = NaiveDateTime::parse_from_str(raw.trim(), DATE_FORMAT_HINT) else {
        return 0;
    };
    let Some(offset) = FixedOffset::east_opt(HO_CHI_MINH_OFFSET_SECONDS) else {
        return 0;
    };
    offset
        .from_local_datetime(&date)
        .single()
        .map_or(0, |local| local.with_timezone(&Utc).timestamp_millis())
}

fn manga_list(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let link_sel = selector("a[href*='/chi-tiet/']")?;
    let mut mangas: Vec<SManga> = Vec::new();
    for element in doc.select(&link_sel) {
        let Some(manga) = manga_card(element, base)? else {
            continue;
        };
        if mangas.iter().any(|existing| existing.url == manga.url) {
            continue;
        }
        mangas.push(manga);
    }
    let next_sel = selector("a.pagination-btn")?;
    let has_next_page = doc
        .select(&next_sel)
        .any(|element| jsoup_text(element).to_lowercase().contains("sau"));
    Ok(MangasPage {
        mangas,
        has_next_page,
    })
}

fn manga_card(element: ElementRef<'_>, base: &Url) -> Result<Option<SManga>, SourceError> {
    let Some(image) = element.select(&selector("img")?).next() else {
        return Ok(None);
    };
    let title = [image.attr("alt"), image.attr("title")]
        .into_iter()
        .flatten()
        .find(|value| !value.trim().is_empty());
    let Some(title) = title else {
        return Ok(None);
    };
    Ok(Some(SManga {
        url: strip_domain(&abs_url(base, element, "href")),
        title: Some(title.to_owned()),
        thumbnail_url: Some(abs_url(base, image, "src")),
        ..SManga::default()
    }))
}

fn translators(doc: &Html) -> Result<(Vec<String>, Option<String>), SourceError> {
    let mut names = Vec::new();
    for name in doc
        .select(&selector(
            "a[href*='/dich-gia/'] .font-black, a.font-black[href*='/dich-gia/']",
        )?)
        .map(jsoup_text)
    {
        if !name.is_empty() && !names.contains(&name) {
            names.push(name);
        }
    }
    let id = doc
        .select(&selector("[x-data*='teamCard(']")?)
        .filter_map(|e| e.attr("x-data"))
        .find_map(|s| {
            s.split_once("teamCard(")?
                .1
                .split_once(')')
                .map(|p| p.0.to_owned())
        })
        .filter(|v| !v.is_empty() && v.chars().all(|c| c.is_ascii_digit()));
    Ok((names, id))
}
fn add_teams(manga: &mut SManga, teams: &[String]) {
    if !teams.is_empty() {
        manga.extra_info.push(ext_common::api::ExtraInfo {
            label: "Nhóm dịch".to_owned(),
            value: teams.join(", "),
        });
    }
}
fn parse_details(doc: &Html, base: &Url, manga_url: &str) -> Result<SManga, SourceError> {
    let title = doc
        .select(&selector("h1")?)
        .next()
        .map(jsoup_text)
        .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))?;
    let raw = doc
        .select(&selector(
            ".otk-hero-title + a + h2, h1.otk-hero-title ~ h2",
        )?)
        .next()
        .map_or_default(jsoup_text);
    let mut alt_titles = Vec::new();
    for t in raw.trim_matches(['(', ')']).split('/').map(str::trim) {
        if !t.is_empty()
            && t.to_lowercase() != title.to_lowercase()
            && !alt_titles.iter().any(|s| s == t)
        {
            alt_titles.push(t.to_owned());
        }
    }
    let score = doc
        .select(&selector(
            ".otk-hero-author-stat:has(.otk-star-row) > span:first-child",
        )?)
        .next()
        .and_then(|e| jsoup_text(e).replace(',', ".").parse::<f64>().ok());
    let votes = doc
        .select(&selector("a.otk-hero-stat-pill")?)
        .map(jsoup_text)
        .find(|v| v.contains("đánh giá"))
        .and_then(|s| parse_count(&s))
        .and_then(|n| i32::try_from(n).ok());
    let author = parse_author(doc)?;
    let genre_sel = selector("div.flex.flex-wrap.gap-2 a")?;
    let genre: Vec<String> = doc.select(&genre_sel).map(jsoup_text).collect();
    let description = doc
        .select(&selector("#description")?)
        .next()
        .map(jsoup_text);
    let thumbnail_url = doc
        .select(&selector("img[alt]")?)
        .next()
        .map(|image| abs_url(base, image, "src"));
    let ongoing = doc
        .select(&selector("a[href*='status=ongoing']")?)
        .next()
        .is_some();
    let completed = doc
        .select(&selector("a[href*='status=completed']")?)
        .next()
        .is_some();
    let status = if ongoing {
        STATUS_ONGOING
    } else if completed {
        STATUS_COMPLETED
    } else {
        STATUS_UNKNOWN
    };
    Ok(SManga {
        url: manga_url.to_owned(),
        title: Some(title),
        author,
        genre: (!genre.is_empty()).then(|| genre.join(", ")),
        alt_titles,
        original_language: genre
            .iter()
            .find_map(|s| ext_common::metadata::comic_type_language(s))
            .map(str::to_owned),
        content_rating: genre
            .iter()
            .any(|s| matches!(s.as_str(), "18+" | "Adult" | "Smut" | "Hentai" | "NSFW"))
            .then_some(ext_common::api::ContentRating::Adults),
        genres: genre,
        rating: score
            .filter(|s| *s > 0.0 && votes.unwrap_or(0) > 0)
            .and_then(|s| ext_common::metadata::rating_from_scale(s, 5.0, votes)),
        stats: ext_common::api::MangaStats {
            views: doc
                .select(&selector(".otk-hero-author-stat:has(i.fa-eye)")?)
                .next()
                .and_then(|e| parse_count(&jsoup_text(e))),
            ..Default::default()
        },
        extra_info: doc
            .select(&selector(".otk-hero-author-stat:has(i.fa-book)")?)
            .next()
            .map(jsoup_text)
            .filter(|s| !s.is_empty())
            .map(|value| ext_common::api::ExtraInfo {
                label: "Số chương".to_owned(),
                value,
            })
            .into_iter()
            .collect(),
        description,
        thumbnail_url,
        status,
        initialized: true,
        ..SManga::default()
    })
}

fn parse_author(doc: &Html) -> Result<Option<String>, SourceError> {
    let h2_sel = selector("h2")?;
    let heading = doc
        .select(&h2_sel)
        .find(|element| jsoup_text(*element).contains("Tác giả"));
    let Some(heading) = heading else {
        return Ok(None);
    };
    let mut names: Vec<String> = Vec::new();
    let mut siblings = heading.next_siblings().filter_map(ElementRef::wrap);
    if let Some(next) = siblings.next()
        && next.value().name() == "div"
    {
        let anchor_sel = selector("a")?;
        names.extend(next.select(&anchor_sel).map(jsoup_text));
    }
    let anchor_sel = selector("a")?;
    for sibling in heading.next_siblings().filter_map(ElementRef::wrap) {
        if sibling.value().name() == "a" {
            names.push(jsoup_text(sibling));
            continue;
        }
        if sibling.value().name() == "div" {
            names.extend(sibling.select(&anchor_sel).map(jsoup_text));
        }
    }
    let joined = names
        .iter()
        .map(|name| name.trim())
        .filter(|name| !name.is_empty())
        .collect::<Vec<_>>()
        .join(", ");
    if !joined.is_empty() {
        return Ok(Some(joined));
    }
    let fallback = heading
        .parent()
        .and_then(ElementRef::wrap)
        .map_or_else(String::new, own_text)
        .replace(':', "");
    let fallback = fallback.trim();
    if fallback.is_empty() || fallback == "Đang cập nhật" {
        return Ok(None);
    }
    Ok(Some(fallback.to_owned()))
}

#[async_trait]
impl Source for Otakusic {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        if let Some(genres) = self.cached_genres() {
            let mut out = vec![sort_filter(), status_filter()];
            if !genres.is_empty() {
                let mut values = vec!["Tất cả".to_owned()];
                values.extend(genres.iter().map(|genre| genre.name.clone()));
                out.push(Filter::Select {
                    name: "Thể loại".to_owned(),
                    values,
                    default: 0,
                });
            }
            return Ok(out);
        }
        let _preload = self.load_genres().await;
        Ok(vec![
            sort_filter(),
            status_filter(),
            Filter::Separator {
                name: String::new(),
            },
            Filter::Header {
                name: FILTER_HINT.to_owned(),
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
            && let PrefValue::Text(text) = value
            && let Ok(mut guard) = self.base_url_override.lock()
        {
            let trimmed = text.trim();
            if trimmed.is_empty() {
                *guard = None;
            } else if let Ok(parsed) = Url::parse(trimmed) {
                *guard = Some(parsed.origin().ascii_serialization());
            }
        }
        Ok(self.build_preferences())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let mut url = self.search_url(page)?;
        url.query_pairs_mut().append_pair("sort", "views");
        self.manga_list(url).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let mut url = self.search_url(page)?;
        url.query_pairs_mut().append_pair("sort", "updated");
        self.manga_list(url).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Some(url) = web_url(query) {
            return match self.get_manga_by_url(&url).await? {
                Some(manga) => Ok(MangasPage {
                    mangas: vec![manga],
                    has_next_page: false,
                }),
                None => Ok(MangasPage::default()),
            };
        }
        let mut url = self.search_url(page)?;
        let sort = selected_state(filters, 0).map_or("updated", sort_uri_part);
        let status = selected_state(filters, 1).and_then(status_uri_part);
        let genres = self.cached_genres().unwrap_or_default();
        let genre = selected_genre(&genres, selected_state(filters, 2));
        {
            let mut pairs = url.query_pairs_mut();
            if !query.is_empty() {
                pairs.append_pair("q", query);
            }
            if let Some(status) = status {
                pairs.append_pair("status", status);
            }
            if let Some(genre) = genre {
                pairs.append_pair("category", &genre);
            }
            pairs.append_pair("sort", sort);
        }
        self.manga_list(url).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (mut details, names, id) = match self.get_doc(&self.manga_url(&manga)).await {
            Ok((doc, base)) => {
                let (names, id) = translators(&doc)?;
                let details = if fetch_details {
                    parse_details(&doc, &base, &manga.url)?
                } else {
                    manga.clone()
                };
                (details, names, id)
            }
            Err(error) => return Err(error),
        };
        let teams = self.translator_names(names, id).await?;
        if fetch_details {
            add_teams(&mut details, &teams);
        }
        details.initialized = true;
        let chapter_list = if fetch_chapters {
            self.chapter_list(&manga, &teams).await?
        } else {
            chapters
        };
        Ok(MangaUpdate {
            manga: details,
            chapters: chapter_list,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|manga| self.manga_url(manga));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(self.chapter_web_url(chapter)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let parts = self.chapter_segments(&chapter.url);
        let (Some(manga_slug), Some(original_slug)) = (parts.first(), parts.get(1)) else {
            return Ok(Vec::new());
        };
        let response: ChaptersResponse = self
            .get_json(Self::api_request(&format!(
                "{}/api/v1/manga/chapters/{manga_slug}",
                self.current_base_url()
            )))
            .await?;
        let Some(dto) = response
            .data
            .iter()
            .find(|dto| &dto.chapter_original_slug == original_slug)
        else {
            return Ok(Vec::new());
        };
        let Some(api_url) = dto.api_url.as_deref() else {
            return Ok(Vec::new());
        };
        if Url::parse(api_url).is_ok() {
            let page_data: ChapterPagesResponse = self.get_json(Self::api_request(api_url)).await?;
            let mut images = page_data.data.item.chapter_image;
            images.sort_by_key(|image| image.image_page);
            return Ok(images
                .into_iter()
                .enumerate()
                .map(|(index, image)| Page {
                    index: i32::try_from(index).unwrap_or(i32::MAX),
                    url: String::new(),
                    image_url: Some(format!(
                        "{}/{}/{}",
                        page_data.data.domain_cdn,
                        page_data.data.item.chapter_path,
                        image.image_file
                    )),
                    music_key: None,
                })
                .collect());
        }
        let names: Vec<String> = serde_json::from_str(api_url).unwrap_or_default();
        Ok(names
            .into_iter()
            .enumerate()
            .map(|(index, name)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(format!(
                    "{}/manga/uploads/chapter/{manga_slug}/{original_slug}/{name}",
                    self.image_base_url()
                )),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .ok_or_else(|| SourceError::Other("missing image URL".to_owned()))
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
        let fetched = self.fetch_to_file(&url).await?;
        if let Some(sender) = progress {
            let _progress_sent = sender.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_to_file(url).await
    }
}

fn sort_filter() -> Filter {
    Filter::Select {
        name: "Sắp xếp".to_owned(),
        values: SORT_VALUES
            .iter()
            .map(|value| (*value).to_owned())
            .collect(),
        default: 0,
    }
}

fn status_filter() -> Filter {
    Filter::Select {
        name: "Trạng thái".to_owned(),
        values: STATUS_VALUES
            .iter()
            .map(|value| (*value).to_owned())
            .collect(),
        default: 0,
    }
}

fn sort_uri_part(state: i32) -> &'static str {
    match state {
        1 => "views",
        2 => "name",
        _ => "updated",
    }
}

fn status_uri_part(state: i32) -> Option<&'static str> {
    match state {
        1 => Some("ongoing"),
        2 => Some("completed"),
        _ => None,
    }
}

fn selected_state(filters: &[FilterChange], at: usize) -> Option<i32> {
    filters
        .iter()
        .rev()
        .find(|change| usize::try_from(change.position).ok() == Some(at))
        .and_then(|change| change.select_state)
}

fn selected_genre(genres: &[GenreOption], state: Option<i32>) -> Option<String> {
    let index = usize::try_from(state?).ok()?;
    if index == 0 {
        return None;
    }
    genres.get(index - 1).map(|genre| genre.value.clone())
}

fn web_url(query: &str) -> Option<Url> {
    Url::parse(query.trim())
        .ok()
        .filter(|url| matches!(url.scheme(), "http" | "https"))
}

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn jsoup_text(element: ElementRef<'_>) -> String {
    let raw: String = element.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn own_text(element: ElementRef<'_>) -> String {
    let raw: String = element
        .children()
        .filter_map(|child| match child.value() {
            Node::Text(text) => Some(text.text.as_ref()),
            Node::Element(element) if element.name() == "br" => Some(" "),
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::Element(_)
            | Node::ProcessingInstruction(_) => None,
        })
        .collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn abs_url(base: &Url, element: ElementRef<'_>, attr: &str) -> String {
    let Some(value) = element
        .attr(attr)
        .map(str::trim)
        .filter(|value| !value.is_empty())
    else {
        return String::new();
    };
    if value.starts_with("//") {
        return format!("{}:{value}", base.scheme());
    }
    if let Some((scheme, rest)) = value.split_once("://")
        && matches!(scheme, "http" | "https")
        && !rest.is_empty()
    {
        return value.to_owned();
    }
    if value.starts_with('/') {
        return format!("{}{value}", base.origin().ascii_serialization());
    }
    base.join(value).map_or_default(Into::into)
}

fn strip_domain(raw_url: &str) -> String {
    if let Some((scheme, rest)) = raw_url.split_once("://")
        && matches!(scheme, "http" | "https")
    {
        return rest
            .find('/')
            .map_or_else(String::new, |index| rest[index..].to_owned());
    }
    raw_url.to_owned()
}

#[derive(Deserialize)]
struct ChaptersResponse {
    data: Vec<ChapterDto>,
}

#[derive(Deserialize)]
struct ChapterDto {
    #[serde(default)]
    is_locked: bool,
    chapter_name: Value,
    chapter_title: Option<String>,
    chapter_slug: String,
    chapter_original_slug: String,
    api_url: Option<String>,
    updated_at: Option<String>,
    public_at: Option<String>,
    status: Option<String>,
}

impl ChapterDto {
    fn chapter_name(&self) -> String {
        match &self.chapter_name {
            Value::String(text) => text.clone(),
            other @ (Value::Null
            | Value::Bool(_)
            | Value::Number(_)
            | Value::Array(_)
            | Value::Object(_)) => other.to_string(),
        }
    }
}

#[derive(Deserialize)]
struct ChapterPagesResponse {
    data: ChapterPagesData,
}

#[derive(Deserialize)]
struct ChapterPagesData {
    domain_cdn: String,
    item: ChapterPagesItem,
}

#[derive(Deserialize)]
struct ChapterPagesItem {
    chapter_path: String,
    chapter_image: Vec<ChapterImage>,
}

#[derive(Deserialize)]
struct ChapterImage {
    image_page: i32,
    image_file: String,
}

fn parse_count(text: &str) -> Option<i64> {
    let start = text.find(|c: char| c.is_ascii_digit())?;
    let raw = text.get(start..)?;
    let end = raw
        .find(|c: char| !c.is_ascii_digit() && !matches!(c, ',' | '.'))
        .unwrap_or(raw.len());
    let digits = raw.get(..end)?;
    let scale = match raw
        .get(end..)?
        .trim_start()
        .chars()
        .next()
        .unwrap_or(' ')
        .to_ascii_lowercase()
    {
        'k' => 3,
        'm' => 6,
        'b' => 9,
        _ => 0,
    };
    if scale == 0 {
        return digits.replace([',', '.'], "").parse().ok();
    }
    let (whole, fraction) = digits.split_once([',', '.']).unwrap_or((digits, ""));
    let padded = format!("{fraction:0<scale$}");
    format!("{whole}{}", padded.get(..scale)?).parse().ok()
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_vietnamese_timestamps() {
        assert_eq!(parse_date(Some("2026-09-15 23:16:22")), 1_789_488_982_000);
        assert_eq!(parse_date(Some("2026-09-15 23:15:46")), 1_789_488_946_000);
        assert_eq!(parse_date(None), 0);
        assert_eq!(parse_date(Some("15/09/2026")), 0);
    }

    #[test]
    fn maps_sort_and_status_states() {
        assert_eq!(sort_uri_part(0), "updated");
        assert_eq!(sort_uri_part(1), "views");
        assert_eq!(sort_uri_part(2), "name");
        assert_eq!(status_uri_part(0), None);
        assert_eq!(status_uri_part(1), Some("ongoing"));
        assert_eq!(status_uri_part(2), Some("completed"));
    }

    #[test]
    fn picks_the_genre_value_of_a_select_state() {
        let genres = vec![
            GenreOption {
                name: "Action".to_owned(),
                value: "action".to_owned(),
            },
            GenreOption {
                name: "Drama".to_owned(),
                value: "drama".to_owned(),
            },
        ];
        assert_eq!(selected_genre(&genres, Some(0)), None);
        assert_eq!(selected_genre(&genres, Some(1)).as_deref(), Some("action"));
        assert_eq!(selected_genre(&genres, Some(3)), None);
    }

    #[test]
    fn builds_the_chapter_web_url_from_the_api_path() {
        let source = Otakusic::new("vi", Net::Tape("unused".into()), Arc::new(|| 0));
        let chapter = SChapter {
            url: "/api/chapter/ban-cung-lop/61b/chuong-61b".to_owned(),
            ..SChapter::default()
        };
        assert_eq!(
            source.chapter_web_url(&chapter),
            "https://otakusic.com/doc-truyen/ban-cung-lop/chuong-61b"
        );
        assert_eq!(source.image_base_url(), "https://img.otakusic.com");
    }

    #[test]
    fn reads_the_manga_slug_from_the_manga_url() {
        assert_eq!(
            manga_slug(BASE_URL, "/chi-tiet/ban-cung-lop").as_deref(),
            Some("ban-cung-lop")
        );
        assert_eq!(manga_slug(BASE_URL, ""), None);
    }
}
