use std::collections::HashMap;
use std::sync::Arc;
use std::sync::OnceLock;

use async_trait::async_trait;
use chrono::{Duration, Months, NaiveDate, TimeZone};
use chrono_tz::Asia::Tokyo;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference,
    ProgressTx, ResolvedResource, SChapter, SManga, STATUS_COMPLETED, STATUS_ONGOING,
    STATUS_UNKNOWN, Source, SourceError, SourceInfo,
};
use ext_common::markdown::MarkdownDescription;
use ext_common::{Net, Request};
use regex::Regex;
use scraper::{ElementRef, Html};
use serde::{Deserialize, Serialize};
use tokio::sync::Mutex;
use url::Url;

use crate::html::{
    abs_attr, element_text, hex_value, percent_decode, selector, strip_divs_inner_html,
};
use crate::image::{descramble, parse_cell_order};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const TITLE_SUFFIX: &str = " Raw Free";
const UPDATING: &str = "Updating";
const FILTER_FETCH_HINT: &str = "「リセット」をタップしてフィルターを読み込む";
const SEARCH_IGNORE_HEADER: &str = "テキスト検索ではジャンルとタグは無視されます";
const PREF_BASE_URL_KEY: &str = "overrideBaseUrl";
const PREF_BASE_URL_TITLE: &str = "Custom Base URL";
const PREF_BASE_URL_MESSAGE: &str = "Leave blank to use the default URL.";

#[derive(Clone, Copy)]
pub(crate) struct SpoilerPlusConfig {
    pub(crate) id: i64,
    pub(crate) name: &'static str,
    pub(crate) lang: &'static str,
    pub(crate) default_base_url: &'static str,
}

#[derive(Clone)]
struct FilterData {
    genres: Vec<(String, String)>,
    tags: Vec<(String, String)>,
}

#[derive(Serialize)]
struct ChapterImagesRequest {
    #[serde(rename = "m")]
    manga_id: i32,
    #[serde(rename = "n")]
    number: serde_json::Number,
}

#[derive(Deserialize)]
struct ChapterImagesDto {
    #[serde(rename = "c")]
    cell_order: String,
    #[serde(rename = "d")]
    image_base: String,
    #[serde(rename = "e")]
    paths: Vec<String>,
}

pub struct SpoilerPlus {
    info: SourceInfo,
    default_base_url: &'static str,
    base_url: Mutex<String>,
    net: Net,
    clock: Clock,
    filter_data: Mutex<Option<FilterData>>,
}

impl SpoilerPlus {
    pub(crate) fn new(config: SpoilerPlusConfig, net: Net, clock: Clock) -> Self {
        let display_name = format!("{} ({})", config.name, config.lang.to_uppercase());
        Self {
            info: SourceInfo {
                id: config.id,
                name: config.name.to_owned(),
                lang: config.lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name,
                base_url: Some(config.default_base_url.to_owned()),
                home_url: Some(config.default_base_url.to_owned()),
            },
            default_base_url: config.default_base_url,
            base_url: Mutex::new(config.default_base_url.to_owned()),
            net,
            clock,
            filter_data: Mutex::new(None),
        }
    }

    async fn current_base_url(&self) -> String {
        self.base_url.lock().await.clone()
    }

    async fn get_text(&self, url: &str) -> Result<(String, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let final_url = Url::parse(&response.url)
            .or_else(|_| Url::parse(url))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let text = String::from_utf8_lossy(&response.body).into_owned();
        Ok((text, final_url))
    }

    async fn get_document(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let (text, final_url) = self.get_text(url).await?;
        Ok((Html::parse_document(&text), final_url))
    }

    async fn get_manga_list(&self, url: &Url) -> Result<MangasPage, SourceError> {
        let (document, base) = self.get_document(url.as_str()).await?;
        let item_sel = selector("div.story_item")?;
        let next_sel = selector("a[rel=next]")?;
        let mut mangas = Vec::new();
        for element in document.select(&item_sel) {
            if let Some(manga) = element_to_s_manga(element, &base)? {
                mangas.push(manga);
            }
        }
        let has_next_page = !mangas.is_empty() && document.select(&next_sel).next().is_some();
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    async fn load_filter_data(&self) -> Result<FilterData, SourceError> {
        let cached = self.filter_data.lock().await.clone();
        if let Some(cached) = cached {
            return Ok(cached);
        }
        let base = self.current_base_url().await;
        let genres = self.fetch_sitemap_terms(&base, "sitemap-genre.xml").await?;
        let tags = self.fetch_sitemap_terms(&base, "sitemap-tag.xml").await?;
        let data = FilterData { genres, tags };
        *self.filter_data.lock().await = Some(data.clone());
        Ok(data)
    }

    async fn fetch_sitemap_terms(
        &self,
        base: &str,
        file: &str,
    ) -> Result<Vec<(String, String)>, SourceError> {
        let url = Url::parse(base)
            .and_then(|u| u.join(&format!("/{file}")))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let (xml, _) = self.get_text(url.as_str()).await?;
        let mut terms = Vec::new();
        for loc in extract_xml_locs(&xml) {
            if let Ok(parsed) = Url::parse(loc)
                && let Some(segment) = parsed.path_segments().and_then(|mut s| s.nth(1))
                && !segment.is_empty()
            {
                terms.push((percent_decode(segment), segment.to_owned()));
            }
        }
        Ok(terms)
    }

    fn build_filters(data: Option<&FilterData>) -> Vec<Filter> {
        let Some(data) = data else {
            return vec![Filter::Header {
                name: FILTER_FETCH_HINT.to_owned(),
            }];
        };
        let mut genre_values = Vec::with_capacity(data.genres.len() + 1);
        genre_values.push("すべて".to_owned());
        genre_values.extend(data.genres.iter().map(|(label, _)| label.clone()));

        let mut tag_values = Vec::with_capacity(data.tags.len() + 1);
        tag_values.push("すべて".to_owned());
        tag_values.extend(data.tags.iter().map(|(label, _)| label.clone()));

        vec![
            Filter::Header {
                name: SEARCH_IGNORE_HEADER.to_owned(),
            },
            Filter::Select {
                name: "ジャンル".to_owned(),
                values: genre_values,
                default: 0,
            },
            Filter::Select {
                name: "タグ".to_owned(),
                values: tag_values,
                default: 0,
            },
        ]
    }

    fn build_manga_url(base: &str, slug: &str) -> Result<Url, SourceError> {
        let mut url = Url::parse(base).map_err(|error| SourceError::Other(error.to_string()))?;
        {
            let mut segments = url
                .path_segments_mut()
                .map_err(|()| SourceError::Other("cannot-be-a-base URL".to_owned()))?;
            segments.pop_if_empty();
            segments.push("manga");
            segments.push(slug);
            segments.push("");
        }
        Ok(url)
    }

    fn build_chapter_url(base: &str, chapter_url: &str) -> Result<Url, SourceError> {
        let mut url = Url::parse(base).map_err(|error| SourceError::Other(error.to_string()))?;
        {
            let mut segments = url
                .path_segments_mut()
                .map_err(|()| SourceError::Other("cannot-be-a-base URL".to_owned()))?;
            segments.pop_if_empty();
            for part in chapter_url.split('/') {
                segments.push(part);
            }
            segments.push("");
        }
        Ok(url)
    }

    fn ranking_url(base: &str, page: i32) -> Result<Url, SourceError> {
        let mut url = Url::parse(base).map_err(|error| SourceError::Other(error.to_string()))?;
        {
            let mut segments = url
                .path_segments_mut()
                .map_err(|()| SourceError::Other("cannot-be-a-base URL".to_owned()))?;
            segments.pop_if_empty();
            segments.push("ranking");
            if page > 1 {
                segments.push(&page.to_string());
            }
            segments.push("");
        }
        Ok(url)
    }

    fn list_url(base: &str, page: i32, term: Option<(&str, &str)>) -> Result<Url, SourceError> {
        let Some((path, encoded_segment)) = term else {
            return Self::ranking_url(base, page);
        };
        let base_trimmed = base.trim_end_matches('/');
        let raw = if page > 1 {
            format!("{base_trimmed}/{path}/{encoded_segment}/page/{page}")
        } else {
            format!("{base_trimmed}/{path}/{encoded_segment}/")
        };
        Url::parse(&raw).map_err(|error| SourceError::Other(error.to_string()))
    }

    async fn fetch_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }
}

#[async_trait]
impl Source for SpoilerPlus {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        let base = self.current_base_url().await;
        let url = Self::ranking_url(&base, page)?;
        self.get_manga_list(&url).await
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let base_str = self.current_base_url().await;
        let url = format!("{}/", base_str.trim_end_matches('/'));
        let (document, base) = self.get_document(&url).await?;
        let title_sel = selector("div.section_title")?;
        let item_sel = selector("div.story_item")?;
        let mut mangas = Vec::new();
        for title_el in document.select(&title_sel) {
            if !element_text(title_el).contains("毎日の更新") {
                continue;
            }
            let next_box = title_el
                .next_siblings()
                .find_map(ElementRef::wrap)
                .filter(|el| {
                    el.value().name() == "div"
                        && el.value().classes().any(|class| class == "recoment_box")
                });
            if let Some(box_el) = next_box {
                for item in box_el.select(&item_sel) {
                    if let Some(manga) = element_to_s_manga(item, &base)? {
                        mangas.push(manga);
                    }
                }
            }
        }
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let base = self.current_base_url().await;
        let url = if query.is_empty() {
            let term = if filters.is_empty() {
                None
            } else {
                let data = self.load_filter_data().await?;
                selected_term(filters, &data)
            };
            Self::list_url(
                &base,
                page,
                term.as_ref().map(|(p, seg)| (*p, seg.as_str())),
            )?
        } else {
            let mut url =
                Url::parse(&base).map_err(|error| SourceError::Other(error.to_string()))?;
            {
                let mut pairs = url.query_pairs_mut();
                pairs.append_pair("s", query);
                if page > 1 {
                    pairs.append_pair("page", &page.to_string());
                }
            }
            url
        };
        self.get_manga_list(&url).await
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let cached = self.filter_data.lock().await.clone();
        if let Some(data) = cached {
            return Ok(Self::build_filters(Some(&data)));
        }
        let initial = Self::build_filters(None);
        let _preload = self.load_filter_data().await;
        Ok(initial)
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        let current = self.current_base_url().await;
        Ok(vec![Preference::EditTextPreference {
            key: Some(PREF_BASE_URL_KEY.to_owned()),
            title: Some(PREF_BASE_URL_TITLE.to_owned()),
            summary: Some(current.clone()),
            visible: true,
            enabled: true,
            current_value: Some(current),
            default: Some(self.default_base_url.to_owned()),
            dialog_title: Some(PREF_BASE_URL_TITLE.to_owned()),
            dialog_message: Some(PREF_BASE_URL_MESSAGE.to_owned()),
            text: None,
        }])
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if let (0, PrefValue::Text(text)) = (position, value) {
            let trimmed = text.trim();
            let next = if trimmed.is_empty() {
                Some(self.default_base_url.to_owned())
            } else {
                Url::parse(trimmed)
                    .ok()
                    .filter(|url| matches!(url.scheme(), "http" | "https"))
                    .map(|url| url.as_str().trim_end_matches('/').to_owned())
            };
            if let Some(next) = next {
                *self.base_url.lock().await = next;
            }
        }
        self.preferences().await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        details: bool,
        chapters_requested: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let base = self.current_base_url().await;
        let url = Self::build_manga_url(&base, &manga.url)?;
        let (document, final_url) = self.get_document(url.as_str()).await?;
        let updated_manga = if details {
            parse_details(&document, &final_url, &manga.url)?
        } else {
            manga
        };
        let updated_chapters = if chapters_requested {
            parse_chapters(&document, &final_url, (self.clock)())?
        } else {
            chapters
        };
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
        let base = self.current_base_url().await;
        let manga_url = match manga {
            Some(item) => Some(Self::build_manga_url(&base, &item.url)?.to_string()),
            None => None,
        };
        let mut chapter_urls = Vec::with_capacity(chapters.len());
        for chapter in chapters {
            chapter_urls.push(Some(
                Self::build_chapter_url(&base, &chapter.url)?.to_string(),
            ));
        }
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let base = self.current_base_url().await;
        let chapter_url = Self::build_chapter_url(&base, &chapter.url)?.to_string();
        let script = {
            let (document, _) = self.get_document(&chapter_url).await?;
            let script_sel = selector("script")?;
            document
                .select(&script_sel)
                .map(|el| el.text().collect::<String>())
                .find(|text| text.contains("window.MangaId"))
                .ok_or_else(|| SourceError::Other("missing window.MangaId script".to_owned()))?
        };

        let manga_id: i32 = manga_id_regex()
            .captures(&script)
            .and_then(|caps| caps.get(1))
            .and_then(|m| m.as_str().parse().ok())
            .ok_or_else(|| SourceError::Other("missing MangaId".to_owned()))?;
        let number_str = chapter_number_regex()
            .captures(&script)
            .and_then(|caps| caps.get(1))
            .map(|m| m.as_str())
            .ok_or_else(|| SourceError::Other("missing CNumber".to_owned()))?;
        let number: serde_json::Number = serde_json::from_str(number_str)
            .map_err(|error| SourceError::Other(format!("invalid CNumber: {error}")))?;

        let body = serde_json::to_vec(&ChapterImagesRequest { manga_id, number })
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let api_url = Url::parse(&base)
            .and_then(|u| u.join("/api/v1/get/c"))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let request = Request::post(api_url.as_str(), body)
            .header("content-type", "application/json; charset=utf-8")
            .header("referer", &chapter_url);
        let response = self.net.send(request).await?.success()?;
        let images: ChapterImagesDto = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(format!("invalid chapter images json: {error}")))?;

        let host = Url::parse(&base)
            .ok()
            .and_then(|u| u.host_str().map(str::to_owned))
            .unwrap_or_default();
        let key = host.bytes().fold(0_u8, |acc, byte| acc ^ byte);
        let image_base_str = decode_hex_xor(&images.image_base, key)?;
        let image_base =
            Url::parse(&image_base_str).map_err(|error| SourceError::Other(error.to_string()))?;
        let cell_order = if images.cell_order.is_empty() {
            None
        } else {
            Some(decode_hex_xor(&images.cell_order, key)?)
        };

        let mut pages = Vec::with_capacity(images.paths.len());
        for (index, path) in images.paths.iter().enumerate() {
            let mut img_url = image_base
                .join(path)
                .map_err(|error| SourceError::Other(error.to_string()))?;
            img_url.set_fragment(cell_order.as_deref());
            pages.push(Page {
                index: i32::try_from(index).unwrap_or(0),
                url: String::new(),
                image_url: Some(img_url.to_string()),
                music_key: None,
            });
        }
        Ok(pages)
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url.clone().ok_or(SourceError::Unsupported)
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<ProgressTx>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
        let order = parse_cell_order(&url);
        let fetched = self.fetch_file(&url).await?;
        let fetched = match order {
            Some(order) => Fetched {
                content_type: "image/webp".to_owned(),
                body: descramble(&fetched.body, &order)?,
            },
            None => fetched,
        };
        if let Some(sender) = progress {
            let _sent = sender.send(100).await;
        }
        Ok(fetched)
    }

    async fn fetch_thumbnail(&self, url: &str) -> Result<Fetched, SourceError> {
        self.fetch_file(url).await
    }

    async fn is_resolvable(&self, url: &str) -> Result<bool, SourceError> {
        let base = self.current_base_url().await;
        Ok(extract_slug(&base, url).is_some())
    }

    async fn resolve(&self, url: &str) -> Result<ResolvedResource, SourceError> {
        let base = self.current_base_url().await;
        let Some(slug) = extract_slug(&base, url) else {
            return Err(SourceError::Unsupported);
        };
        let manga_url = Self::build_manga_url(&base, &slug)?;
        let (document, final_url) = self.get_document(manga_url.as_str()).await?;
        let manga = parse_details(&document, &final_url, &slug)?;
        Ok(ResolvedResource::Manga {
            manga,
            chapter: None,
        })
    }
}

fn selected_term(filters: &[FilterChange], data: &FilterData) -> Option<(&'static str, String)> {
    let genre_idx = select_state(filters, 1);
    if genre_idx > 0
        && let Some((_, seg)) = data.genres.get(genre_idx - 1)
    {
        return Some(("genre", seg.clone()));
    }
    let tag_idx = select_state(filters, 2);
    if tag_idx > 0
        && let Some((_, seg)) = data.tags.get(tag_idx - 1)
    {
        return Some(("tag", seg.clone()));
    }
    None
}

fn select_state(filters: &[FilterChange], position: i32) -> usize {
    filters
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .unwrap_or(0)
}

fn extract_slug(base: &str, raw_url: &str) -> Option<String> {
    let base_host = Url::parse(base).ok()?.host_str()?.to_owned();
    let parsed = Url::parse(raw_url).ok()?;
    if parsed.host_str() != Some(base_host.as_str()) {
        return None;
    }
    let segments: Vec<String> = parsed
        .path_segments()?
        .map(percent_decode)
        .filter(|segment| !segment.is_empty())
        .collect();
    if segments.first().map(String::as_str) != Some("manga") {
        return None;
    }
    let slug = segments.get(1)?;
    slug.ends_with("-raw-free").then(|| slug.clone())
}

fn element_to_s_manga(element: ElementRef<'_>, base: &Url) -> Result<Option<SManga>, SourceError> {
    let link_sel1 = selector("div.mg_name a")?;
    let link_sel2 = selector("div.story_name a")?;
    let link_sel3 = selector("a")?;
    let img_sel = selector("div.story_images img")?;

    let link = element
        .select(&link_sel1)
        .next()
        .or_else(|| element.select(&link_sel2).next())
        .or_else(|| element.select(&link_sel3).next());
    let Some(link) = link else {
        return Ok(None);
    };
    let Some(href) = abs_attr(link, "href", base) else {
        return Ok(None);
    };
    let Ok(parsed_href) = Url::parse(&href) else {
        return Ok(None);
    };
    let Some(slug) = parsed_href.path_segments().and_then(|mut segments| {
        segments.find_map(|segment| {
            let decoded = percent_decode(segment);
            (!decoded.is_empty() && decoded != "manga").then_some(decoded)
        })
    }) else {
        return Ok(None);
    };
    let raw_title = element_text(link);
    let title = raw_title
        .strip_suffix(TITLE_SUFFIX)
        .unwrap_or(&raw_title)
        .to_owned();
    let thumbnail_url = element
        .select(&img_sel)
        .next()
        .and_then(|img| abs_attr(img, "src", base));
    Ok(Some(SManga {
        url: slug,
        title: Some(title),
        thumbnail_url,
        ..SManga::default()
    }))
}

fn parse_details(document: &Html, base: &Url, slug: &str) -> Result<SManga, SourceError> {
    let info_sel = selector("div.detail_story")?;
    let row_sel = selector("div.detail_listInfo div.item")?;
    let label_sel = selector("div.info_label")?;
    let value_sel = selector("div.info_value")?;
    let title_sel = selector("div.detail_name h1")?;
    let avatar_sel = selector("div.detail_avatar img")?;
    let link_sel = selector("a")?;
    let review_sel = selector("div.detail_reviewContent")?;

    let info = document
        .select(&info_sel)
        .next()
        .ok_or_else(|| SourceError::Other("missing div.detail_story".to_owned()))?;
    let mut rows: HashMap<String, ElementRef<'_>> = HashMap::new();
    for row in info.select(&row_sel) {
        if let (Some(label), Some(value)) =
            (row.select(&label_sel).next(), row.select(&value_sel).next())
        {
            rows.insert(element_text(label), value);
        }
    }
    let raw_title = info
        .select(&title_sel)
        .next()
        .map(element_text)
        .ok_or_else(|| SourceError::Other("missing div.detail_name h1".to_owned()))?;
    let manga_title = raw_title
        .strip_suffix(TITLE_SUFFIX)
        .unwrap_or(&raw_title)
        .to_owned();
    let thumbnail_url = info
        .select(&avatar_sel)
        .next()
        .and_then(|img| abs_attr(img, "src", base));
    let author = rows
        .get("Author")
        .map(|el| element_text(*el))
        .filter(|text| text != UPDATING);
    let artist = rows
        .get("Artist")
        .map(|el| element_text(*el))
        .filter(|text| text != UPDATING);
    let status = match rows
        .get("Status")
        .map(|el| element_text(*el).to_lowercase())
        .as_deref()
    {
        Some("on going" | "ongoing") => STATUS_ONGOING,
        Some("completed" | "complete") => STATUS_COMPLETED,
        _ => STATUS_UNKNOWN,
    };
    let mut genres = Vec::new();
    if let Some(cat_el) = rows.get("Categories") {
        for link in cat_el.select(&link_sel) {
            let text = element_text(link);
            if !genres.iter().any(|existing| existing == &text) {
                genres.push(text);
            }
        }
    }
    let alt_titles = rows
        .get("Other name")
        .map(|el| element_text(*el))
        .filter(|text| !text.trim().is_empty() && text != &manga_title)
        .into_iter()
        .collect();
    let description = document.select(&review_sel).next().and_then(|content| {
        let cleaned = strip_divs_inner_html(content);
        let mut md = MarkdownDescription::default();
        md.description_html(&cleaned, base.as_str(), false);
        md.build()
    });

    Ok(SManga {
        url: slug.to_owned(),
        title: Some(manga_title),
        thumbnail_url,
        author,
        artist,
        status,
        genres,
        alt_titles,
        description,
        initialized: true,
        ..SManga::default()
    })
}

fn parse_chapters(document: &Html, base: &Url, now_ms: i64) -> Result<Vec<SChapter>, SourceError> {
    let link_sel = selector("div.chapter_box li div.item > a[href]")?;
    let p_sel = selector("p")?;
    let mut chapters = Vec::new();
    for link in document.select(&link_sel) {
        let Some(href) = abs_attr(link, "href", base) else {
            continue;
        };
        let Ok(parsed_href) = Url::parse(&href) else {
            continue;
        };
        let url = parsed_href.path_segments().map_or_default(|segments| {
            segments
                .map(percent_decode)
                .filter(|seg| !seg.is_empty())
                .collect::<Vec<_>>()
                .join("/")
        });
        let date_text = link
            .parent()
            .and_then(ElementRef::wrap)
            .and_then(|parent| parent.select(&p_sel).next())
            .map(element_text);
        let date_upload = parse_date(date_text.as_deref(), now_ms);
        chapters.push(SChapter {
            url,
            name: element_text(link),
            chapter_number: -1.0,
            number: Some("nan".to_owned()),
            date_upload,
            ..SChapter::default()
        });
    }
    Ok(chapters)
}

fn parse_date(text: Option<&str>, now_ms: i64) -> i64 {
    let Some(text) = text else {
        return 0;
    };
    if let Some(caps) = relative_date_regex().captures(text)
        && let (Some(amount_match), Some(unit_match)) = (caps.get(1), caps.get(2))
        && let Ok(amount) = amount_match.as_str().parse::<i64>()
        && let Some(now_utc) = chrono::DateTime::from_timestamp_millis(now_ms)
    {
        let now_tokyo = now_utc.with_timezone(&Tokyo);
        let shifted = match unit_match.as_str() {
            "秒" => Some(now_tokyo - Duration::seconds(amount)),
            "分" => Some(now_tokyo - Duration::minutes(amount)),
            "時間" => Some(now_tokyo - Duration::hours(amount)),
            "日" => Some(now_tokyo - Duration::days(amount)),
            "週間" => Some(now_tokyo - Duration::weeks(amount)),
            "ヶ月" => u32::try_from(amount)
                .ok()
                .and_then(|months| now_tokyo.checked_sub_months(Months::new(months))),
            "年" => u32::try_from(amount)
                .ok()
                .and_then(|years| years.checked_mul(12))
                .and_then(|months| now_tokyo.checked_sub_months(Months::new(months))),
            _ => None,
        };
        if let Some(dt) = shifted {
            return dt.timestamp_millis();
        }
    }
    let Ok(date) = NaiveDate::parse_from_str(text.trim(), "%Y年%m月%d日") else {
        return 0;
    };
    let Some(naive) = date.and_hms_opt(0, 0, 0) else {
        return 0;
    };
    Tokyo
        .from_local_datetime(&naive)
        .earliest()
        .map_or(0, |dt| dt.timestamp_millis())
}

fn decode_hex_xor(hex: &str, key: u8) -> Result<String, SourceError> {
    let bytes = hex.as_bytes();
    if !bytes.len().is_multiple_of(2) {
        return Err(SourceError::Other("odd hex length".to_owned()));
    }
    let mut decoded = Vec::with_capacity(bytes.len() / 2);
    let (chunks, _) = bytes.as_chunks::<2>();
    for &[hi, lo] in chunks {
        let (Some(hi_val), Some(lo_val)) = (hex_value(hi), hex_value(lo)) else {
            return Err(SourceError::Other("invalid hex digit".to_owned()));
        };
        decoded.push(((hi_val << 4) | lo_val) ^ key);
    }
    String::from_utf8(decoded).map_err(|error| SourceError::Other(format!("utf8 decode: {error}")))
}

fn extract_xml_locs(xml: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut rest = xml;
    while let Some(start) = rest.find("<loc>") {
        let Some(after_open) = rest.get(start + 5..) else {
            break;
        };
        let Some(end) = after_open.find("</loc>") else {
            break;
        };
        if let Some(content) = after_open.get(..end) {
            out.push(content.trim());
        }
        let Some(next) = after_open.get(end + 6..) else {
            break;
        };
        rest = next;
    }
    out
}

fn manga_id_regex() -> &'static Regex {
    static REGEX: OnceLock<Regex> = OnceLock::new();
    REGEX.get_or_init(|| {
        #[expect(clippy::expect_used, reason = "static regex pattern is valid")]
        Regex::new(r"window\.MangaId\s*=\s*(\d+)").expect("valid regex")
    })
}

fn chapter_number_regex() -> &'static Regex {
    static REGEX: OnceLock<Regex> = OnceLock::new();
    REGEX.get_or_init(|| {
        #[expect(clippy::expect_used, reason = "static regex pattern is valid")]
        Regex::new(r"window\.CNumber\s*=\s*([\d.]+)").expect("valid regex")
    })
}

fn relative_date_regex() -> &'static Regex {
    static REGEX: OnceLock<Regex> = OnceLock::new();
    REGEX.get_or_init(|| {
        #[expect(clippy::expect_used, reason = "static regex pattern is valid")]
        Regex::new(r"(\d+)\s*(秒|分|時間|日|週間|ヶ月|年)前").expect("valid regex")
    })
}
