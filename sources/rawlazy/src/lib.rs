mod settings;
#[cfg(target_arch = "wasm32")]
mod wasm;

use std::collections::HashSet;
use std::sync::{Arc, LazyLock, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use percent_encoding::percent_decode_str;
use regex::Regex;
use scraper::{ElementRef, Html, Node, Selector};
use serde::Deserialize;
use tokio::sync::Mutex as AsyncMutex;
use tokio::sync::mpsc::Sender;
use url::{Url, form_urlencoded};

use crate::settings::Settings;
use ext_common::markdown::MarkdownDescription;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://rawlazy.io";
const SOURCE_ID: i64 = 688_727_597_644_760_193;
const AJAX_PATH: &str = "/wp-admin/admin-ajax.php";
const CATEGORIES_PATH: &str = "/wp-json/wp/v2/categories";
const MANGA_PATH: &str = "manga-lazy";
const GENRE_PATH: &str = "genres";
const ALL_CATEGORIES: &str = "0";
const FILTER_FETCH_HINT: &str = "「リセット」をタップしてフィルターを読み込む";
const SEARCH_GENRE_HINT: &str = "キーワード検索ではジャンルは無視されます";
const MISSING_IMAGES: &str = "画像が見つかりません。WebViewで開いてください";

static ZING_CONFIG_REGEX: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"zing\s*=\s*(\{.*?\})").ok());
static POST_ID_REGEX: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\bp:\s*(\d+)").ok());
static TITLE_SUFFIX_REGEX: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"\s*\(Raw\s*[-–]\s*Free\)").ok());

#[derive(Deserialize)]
struct AjaxDto {
    #[serde(rename = "mes")]
    html: String,
    going: Option<String>,
}

#[derive(Deserialize)]
struct DecodeImagesDto {
    #[serde(rename = "mes")]
    html: String,
    going: i32,
    img_index: i32,
}

#[derive(Deserialize)]
struct ZingConfigDto {
    nonce: String,
}

#[derive(Deserialize)]
struct CategoryDto {
    id: i64,
    name: String,
}

pub struct RawLazy {
    info: SourceInfo,
    net: Net,
    settings: Settings,
    nonce: AsyncMutex<Option<String>>,
    genres: Mutex<Option<Vec<(String, String)>>>,
}

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn remove_title_suffix(input: &str) -> String {
    TITLE_SUFFIX_REGEX.as_ref().map_or_else(
        || input.to_owned(),
        |re| re.replace_all(input, "").into_owned(),
    )
}

fn resolve_url(base: &str, relative: &str) -> String {
    if relative.is_empty() {
        return String::new();
    }
    if relative.starts_with("https://") || relative.starts_with("http://") {
        return relative.to_owned();
    }
    Url::parse(base)
        .and_then(|base_url| base_url.join(relative))
        .map_or_else(|_| relative.to_owned(), String::from)
}

fn without_domain(base: &str, href: &str) -> String {
    let resolved = resolve_url(base, href);
    Url::parse(&resolved).map_or(resolved, |url| {
        let mut out = percent_decode_str(url.path())
            .decode_utf8_lossy()
            .into_owned();
        if let Some(query) = url.query() {
            out.push('?');
            out.push_str(query);
        }
        if let Some(fragment) = url.fragment() {
            out.push('#');
            out.push_str(fragment);
        }
        out
    })
}

fn encode_form(fields: &[(&str, &str)]) -> Vec<u8> {
    form_urlencoded::Serializer::new(String::new())
        .extend_pairs(fields.iter().copied())
        .finish()
        .into_bytes()
}

fn extract_zing_config(document: &Html) -> Result<ZingConfigDto, SourceError> {
    let script_sel = selector("script")?;
    let regex = ZING_CONFIG_REGEX
        .as_ref()
        .ok_or_else(|| SourceError::Other("invalid zing config regex".to_owned()))?;
    for script in document.select(&script_sel) {
        let data: String = script.text().collect();
        if data.contains("zing =")
            && let Some(caps) = regex.captures(&data)
            && let Some(json) = caps.get(1)
        {
            return serde_json::from_str(json.as_str())
                .map_err(|error| SourceError::Other(format!("invalid zing config JSON: {error}")));
        }
    }
    Err(SourceError::Other("missing zing config".to_owned()))
}

fn extract_reader_fields(document: &Html) -> Result<Option<(String, String)>, SourceError> {
    let script_sel = selector("script")?;
    let post_id_regex = POST_ID_REGEX
        .as_ref()
        .ok_or_else(|| SourceError::Other("invalid post id regex".to_owned()))?;
    let reader_script = document
        .select(&script_sel)
        .map(|script| script.text().collect::<String>())
        .find(|data| data.contains("decode_images"));
    let Some(reader) = reader_script else {
        return Ok(None);
    };
    let post_id = post_id_regex
        .captures(&reader)
        .and_then(|caps| caps.get(1))
        .map(|m| m.as_str().to_owned())
        .ok_or_else(|| SourceError::Other("missing post id in reader script".to_owned()))?;
    let config = extract_zing_config(document)?;
    Ok(Some((post_id, config.nonce)))
}

fn own_text(element: ElementRef<'_>) -> String {
    element
        .children()
        .filter_map(|child| match child.value() {
            Node::Text(text) => Some(text.text.as_ref()),
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::Element(_)
            | Node::ProcessingInstruction(_) => None,
        })
        .collect::<Vec<_>>()
        .join("")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn element_text(element: ElementRef<'_>) -> String {
    element
        .text()
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn extract_views(document: &Html) -> Result<Option<String>, SourceError> {
    let div_sel = selector("div")?;
    for div in document.select(&div_sel) {
        let has_views_label = div
            .children()
            .filter_map(ElementRef::wrap)
            .any(|child| child.value().name() == "strong" && own_text(child).contains("Views:"));
        if has_views_label {
            let text = own_text(div);
            if !text.is_empty() {
                return Ok(Some(text));
            }
        }
    }
    Ok(None)
}

fn parse_details(document: &Html, base_url: &str) -> Result<SManga, SourceError> {
    let title_sel = selector("h1:not(.blog-name)")?;
    let heading = document
        .select(&title_sel)
        .next()
        .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))?;
    let title = remove_title_suffix(&element_text(heading));
    let thumb_sel = selector("img.thumb")?;
    let thumbnail_url = document
        .select(&thumb_sel)
        .next()
        .and_then(|img| img.attr("src"))
        .map(|src| resolve_url(base_url, src));
    let genre_sel = selector(".genres-wrap a")?;
    let genres: Vec<String> = document.select(&genre_sel).map(element_text).collect();

    let views = extract_views(document)?;
    let content_sel = selector(".content-text")?;
    let content_text = document.select(&content_sel).next().map(|e| e.inner_html());
    let mut md = MarkdownDescription::default();

    if let Some(text) = content_text {
        md.description_html(&text, base_url, false);
    }
    Ok(SManga {
        title: Some(title),
        thumbnail_url,
        genres,
        stats: ext_common::api::MangaStats {
            views: views.as_deref().and_then(parse_count),
            ..Default::default()
        },
        description: md.build(),
        initialized: true,
        ..SManga::default()
    })
}

fn parse_chapters(document: &Html, base_url: &str) -> Result<Vec<SChapter>, SourceError> {
    let link_sel = selector(".chapters-list a")?;
    let span_sel = selector("span")?;
    let mut seen = HashSet::new();
    let mut chapters = Vec::new();
    for link in document.select(&link_sel) {
        let Some(href) = link.attr("href") else {
            continue;
        };
        let url = without_domain(base_url, href);
        if !seen.insert(url.clone()) {
            continue;
        }
        let span = link
            .select(&span_sel)
            .next()
            .ok_or_else(|| SourceError::Other("missing chapter name span".to_owned()))?;
        chapters.push(SChapter {
            url,
            name: element_text(span),
            chapter_number: -1.0,
            ..SChapter::default()
        });
    }
    Ok(chapters)
}

fn manga_from_card(element: ElementRef<'_>, base_url: &str) -> Result<SManga, SourceError> {
    let link_sel = selector("h2.name a")?;
    let img_sel = selector("img")?;
    let genre_sel = selector("h3 a")?;
    let link = element
        .select(&link_sel)
        .next()
        .ok_or_else(|| SourceError::Other("missing manga card link".to_owned()))?;
    let href = link.attr("href").unwrap_or_default();
    let title = remove_title_suffix(&element_text(link));
    let thumbnail_url = element
        .select(&img_sel)
        .next()
        .and_then(|img| img.attr("src"))
        .map(|src| resolve_url(base_url, src));
    let genres: Vec<String> = element.select(&genre_sel).map(element_text).collect();

    Ok(SManga {
        url: without_domain(base_url, href),
        title: Some(title),
        thumbnail_url,
        genres,
        ..SManga::default()
    })
}

impl RawLazy {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "RawLazy".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("RawLazy ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            settings: Settings::new(BASE_URL),
            nonce: AsyncMutex::new(None),
            genres: Mutex::new(None),
        }
    }

    fn base_url(&self) -> String {
        self.settings.base_url()
    }

    fn ajax_url(&self) -> String {
        format!("{}{AJAX_PATH}", self.base_url())
    }

    fn is_site_host(&self, url: &Url) -> bool {
        let base = self.base_url();
        let Ok(base_parsed) = Url::parse(&base) else {
            return false;
        };
        let Some(base_host) = base_parsed.host_str() else {
            return false;
        };
        let Some(url_host) = url.host_str() else {
            return false;
        };
        if url_host == base_host {
            return true;
        }
        let labels: Vec<&str> = url_host.split('.').collect();
        matches!(labels.as_slice(), [label,_] if *label == base_host.split('.').next().unwrap_or_default())
    }

    async fn get_doc(&self, url: String) -> Result<Html, SourceError> {
        let parsed = Url::parse(&url)
            .map_err(|error| SourceError::Other(format!("invalid url {url}: {error}")))?;
        let response = self
            .net
            .send(Request::get(parsed.as_str()))
            .await?
            .success()?;
        Ok(Html::parse_document(&response.text()))
    }

    async fn fresh_nonce(&self, stale: Option<&str>) -> Result<String, SourceError> {
        let mut guard = self.nonce.lock().await;
        if let Some(current) = guard.as_deref()
            && Some(current) != stale
        {
            return Ok(current.to_owned());
        }
        let doc = self.get_doc(format!("{}/", self.base_url())).await?;
        let config = extract_zing_config(&doc)?;
        *guard = Some(config.nonce.clone());
        drop(guard);
        Ok(config.nonce)
    }

    async fn ajax(&self, fields: &[(&str, &str)]) -> Result<AjaxDto, SourceError> {
        let current = {
            let guard = self.nonce.lock().await;
            guard.clone()
        };
        let nonce = match current {
            Some(value) => value,
            None => self.fresh_nonce(None).await?,
        };
        let first = self.post_ajax(fields, &nonce).await?;
        if first.code == 403 {
            let next_nonce = self.fresh_nonce(Some(&nonce)).await?;
            let retry = self.post_ajax(fields, &next_nonce).await?.success()?;
            return serde_json::from_slice(&retry.body)
                .map_err(|error| SourceError::Other(format!("invalid ajax JSON: {error}")));
        }
        let ok = first.success()?;
        serde_json::from_slice(&ok.body)
            .map_err(|error| SourceError::Other(format!("invalid ajax JSON: {error}")))
    }

    async fn post_ajax(
        &self,
        fields: &[(&str, &str)],
        nonce: &str,
    ) -> Result<ext_common::Response, SourceError> {
        let mut all_fields = Vec::with_capacity(fields.len() + 2);
        all_fields.push(("action", "z_do_ajax"));
        all_fields.extend_from_slice(fields);
        all_fields.push(("nonce", nonce));
        let body = encode_form(&all_fields);
        let request = Request::post(self.ajax_url(), body)
            .header("Content-Type", "application/x-www-form-urlencoded");
        self.net.send(request).await
    }

    async fn list_page(&self, category: &str, page: i32) -> Result<MangasPage, SourceError> {
        let page_str = page.to_string();
        let result = self
            .ajax(&[
                ("_action", "loadmore_tr"),
                ("p", &page_str),
                ("category_id", category),
            ])
            .await?;
        let base = self.base_url();
        let fragment = Html::parse_fragment(&result.html);
        let card_sel = selector(".entry-tag")?;
        let mut mangas = Vec::new();
        for card in fragment.select(&card_sel) {
            mangas.push(manga_from_card(card, &base)?);
        }
        Ok(MangasPage {
            mangas,
            has_next_page: result.going.as_deref() == Some("yes"),
        })
    }

    async fn load_filter_data(&self) -> Result<Vec<(String, String)>, SourceError> {
        let mut categories = Vec::new();
        let mut page = 1_i32;
        loop {
            let mut url = Url::parse(&format!("{}{CATEGORIES_PATH}", self.base_url()))
                .map_err(|error| SourceError::Other(format!("invalid categories url: {error}")))?;
            url.query_pairs_mut()
                .append_pair("per_page", "100")
                .append_pair("page", &page.to_string())
                .append_pair("_fields", "id,name");
            let response = self.net.send(Request::get(url.as_str())).await?.success()?;
            let total_pages: i32 = response
                .header("X-WP-TotalPages")
                .and_then(|value| value.parse().ok())
                .unwrap_or(1);
            let batch: Vec<CategoryDto> = serde_json::from_slice(&response.body)
                .map_err(|error| SourceError::Other(format!("invalid categories JSON: {error}")))?;
            categories.extend(batch.into_iter().map(|cat| (cat.name, cat.id.to_string())));
            if page >= total_pages {
                break;
            }
            page += 1;
        }
        if let Ok(mut guard) = self.genres.lock() {
            *guard = Some(categories.clone());
        }
        Ok(categories)
    }

    fn cached_genres(&self) -> Option<Vec<(String, String)>> {
        self.genres.lock().ok().and_then(|guard| guard.clone())
    }

    async fn search_by_url(&self, url: &Url, page: i32) -> Result<Option<MangasPage>, SourceError> {
        if !self.is_site_host(url) {
            return Ok(None);
        }
        let segments: Vec<&str> = url
            .path_segments()
            .map_or_default(|iter| iter.filter(|s| !s.is_empty()).collect());
        if segments.len() == 2 && *segments.first().ok_or(SourceError::NotFound)? == GENRE_PATH {
            let mut cat_url = Url::parse(&format!("{}{CATEGORIES_PATH}", self.base_url()))
                .map_err(|error| SourceError::Other(format!("invalid category url: {error}")))?;
            cat_url
                .query_pairs_mut()
                .append_pair("slug", segments.get(1).ok_or(SourceError::NotFound)?)
                .append_pair("_fields", "id,name");
            let response = self
                .net
                .send(Request::get(cat_url.as_str()))
                .await?
                .success()?;
            let cats: Vec<CategoryDto> = serde_json::from_slice(&response.body)
                .map_err(|error| SourceError::Other(format!("invalid category JSON: {error}")))?;
            let Some(category) = cats.first() else {
                return Ok(Some(MangasPage {
                    mangas: Vec::new(),
                    has_next_page: false,
                }));
            };
            return self
                .list_page(&category.id.to_string(), page)
                .await
                .map(Some);
        }
        let base = self.base_url();
        let manga_url = if segments.len() == 2
            && *segments.first().ok_or(SourceError::NotFound)? == MANGA_PATH
        {
            format!(
                "{base}/{MANGA_PATH}/{}/",
                *segments.get(1).ok_or(SourceError::NotFound)?
            )
        } else if segments.len() == 1 {
            let chapter_doc = self
                .get_doc(format!(
                    "{base}/{}/",
                    *segments.first().ok_or(SourceError::NotFound)?
                ))
                .await?;
            let link_sel = selector(".manga-name a")?;
            let Some(href) = chapter_doc
                .select(&link_sel)
                .next()
                .and_then(|el| el.attr("href"))
            else {
                return Ok(None);
            };
            resolve_url(&base, href)
        } else {
            return Ok(None);
        };
        let doc = self.get_doc(manga_url.clone()).await?;
        let mut manga = parse_details(&doc, &base)?;
        manga.url = without_domain(&base, &manga_url);
        Ok(Some(MangasPage {
            mangas: vec![manga],
            has_next_page: false,
        }))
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

#[async_trait]
impl Source for RawLazy {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        let Some(genres) = self.cached_genres() else {
            let _preload = self.load_filter_data().await;
            return Ok(vec![Filter::Header {
                name: FILTER_FETCH_HINT.to_owned(),
            }]);
        };
        if genres.is_empty() {
            return Ok(Vec::new());
        }
        let mut values = Vec::with_capacity(genres.len() + 1);
        values.push("すべて".to_owned());
        values.extend(genres.into_iter().map(|(name, _)| name));
        Ok(vec![
            Filter::Header {
                name: SEARCH_GENRE_HINT.to_owned(),
            },
            Filter::Select {
                name: "ジャンル".to_owned(),
                values,
                default: 0,
            },
        ])
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self.settings.preferences())
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        self.settings.set(position, value);
        Ok(self.settings.preferences())
    }

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        let result = self.ajax(&[("_action", "load_top")]).await?;
        let base = self.base_url();
        let fragment = Html::parse_fragment(&result.html);
        let card_sel = selector(".swiper-slide .entry")?;
        let mut mangas = Vec::new();
        for card in fragment.select(&card_sel) {
            mangas.push(manga_from_card(card, &base)?);
        }
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.list_page(ALL_CATEGORIES, page).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Ok(parsed) = Url::parse(query.trim())
            && matches!(parsed.scheme(), "http" | "https")
            && let Some(found) = self.search_by_url(&parsed, page).await?
        {
            return Ok(found);
        }
        if !query.is_empty() {
            let base = self.base_url();
            let mut url = Url::parse(&format!("{base}/"))
                .map_err(|error| SourceError::Other(format!("invalid search url: {error}")))?;
            url.query_pairs_mut().append_pair("s_manga", query);
            let doc = self.get_doc(url.to_string()).await?;
            let card_sel = selector(".row-of-mangas .entry-tag")?;
            let mut mangas = Vec::new();
            for card in doc.select(&card_sel) {
                mangas.push(manga_from_card(card, &base)?);
            }
            return Ok(MangasPage {
                mangas,
                has_next_page: false,
            });
        }
        let category = self
            .cached_genres()
            .and_then(|genres| {
                let idx = filters
                    .iter()
                    .find(|change| change.position == 1)
                    .and_then(|change| change.select_state)
                    .and_then(|state| usize::try_from(state).ok())?;
                idx.checked_sub(1)
                    .and_then(|pos| genres.get(pos))
                    .map(|(_, id)| id.clone())
            })
            .unwrap_or_else(|| ALL_CATEGORIES.to_owned());
        self.list_page(&category, page).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let base = self.base_url();
        let doc = self.get_doc(format!("{base}{}", manga.url)).await?;
        let updated_manga = parse_details(&doc, &base)?;
        let chapters = parse_chapters(&doc, &base)?;
        Ok(MangaUpdate {
            manga: updated_manga,
            chapters,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let base = self.base_url();
        let manga_url = manga.map(|entry| format!("{base}{}", entry.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{base}{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let base = self.base_url();
        let chapter_url = format!("{base}{}", chapter.url);
        let fields = {
            let doc = self.get_doc(chapter_url).await?;
            extract_reader_fields(&doc)?
        };
        let Some((post_id, nonce)) = fields else {
            return Err(SourceError::Other(MISSING_IMAGES.to_owned()));
        };
        let img_sel = selector("img")?;
        let mut img_index = 0_i32;
        let mut content = String::new();
        let mut images = Vec::new();
        loop {
            let index_str = img_index.to_string();
            let body = encode_form(&[
                ("action", "z_do_ajax"),
                ("_action", "decode_images"),
                ("p", &post_id),
                ("nonce", &nonce),
                ("img_index", &index_str),
                ("content", &content),
            ]);
            let request = Request::post(self.ajax_url(), body)
                .header("Content-Type", "application/x-www-form-urlencoded");
            let response = self.net.send(request).await?.success()?;
            let result: DecodeImagesDto = serde_json::from_slice(&response.body)
                .map_err(|error| SourceError::Other(format!("invalid reader JSON: {error}")))?;
            content.push_str(&result.html);
            let fragment = Html::parse_fragment(&result.html);
            let batch: Vec<String> = fragment
                .select(&img_sel)
                .map(|img| resolve_url(&base, img.attr("src").unwrap_or_default()))
                .collect();
            let batch_empty = batch.is_empty();
            images.extend(batch);
            let advanced = result.img_index > img_index;
            img_index = result.img_index;
            if !(result.going == 1 && !batch_empty && advanced) {
                break;
            }
        }
        Ok(images
            .into_iter()
            .enumerate()
            .map(|(index, image_url)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(image_url),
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
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = self.image_url(page).await?;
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

fn parse_count(raw: &str) -> Option<i64> {
    let value = raw.trim().trim_start_matches(|c: char| !c.is_ascii_digit());
    let (digits, suffix) = value.split_at(
        value
            .find(|c: char| !c.is_ascii_digit() && !matches!(c, ',' | '.'))
            .unwrap_or(value.len()),
    );
    let scale = match suffix
        .trim()
        .chars()
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase()
    {
        'k' => 1000,
        'm' => 1_000_000,
        'b' => 1_000_000_000,
        _ => return digits.replace([',', '.'], "").parse().ok(),
    };
    let value = digits.replace(',', ".").parse::<f64>().ok()? * f64::from(scale);
    format!("{value:.0}").parse().ok()
}
