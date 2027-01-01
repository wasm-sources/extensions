#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, LazyLock, Mutex};

use async_trait::async_trait;
use chrono::{FixedOffset, NaiveDate, TimeZone};
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::{Element as _, ElementRef, Html, Node, Selector};
use serde::Deserialize;
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://meosua.org";
const SOURCE_ID: i64 = 2_280_384_130_624_669_648;
const FILTER_HINT: &str = "Tap 'Reset' to load filters";
const PREF_OVERRIDE_BASE_URL: &str = "overrideBaseUrl";
const PREF_TITLE: &str = "Tên miền tự chọn";
const PREF_DIALOG_MESSAGE: &str = "Bỏ trống để sử dụng giá trị mặc định";
const LOCKED_CHAPTER_MESSAGE: &str =
    "Vui lòng đăng nhập vào tài khoản phù hợp bằng webview để xem chương này";
const HO_CHI_MINH_OFFSET_SECONDS: i32 = 7 * 60 * 60;
const COMPLETED: i32 = 2;
const ONGOING: i32 = 1;

const QUERY_SET: &percent_encoding::AsciiSet = &percent_encoding::NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~');

const MANGA_ARTICLE: &str = "article.uk-panel.uk-margin-small-bottom";
const CHAPTER_ITEMS: &str =
    "#chapter-list-tab .chapter-item, .tab-story .chapter-list .chapter-item";

static CHAPTER_NAME_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?i)chap\s*\d+(?:\.\d+)?").ok());
static CHAPTER_WORD_RE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"(?i)chap").ok());
static CHAPTER_PAGE_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"[?&]trang=(\d+)").ok());
static MULTI_SPACE_RE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\s+").ok());
static PLACEHOLDER_IMAGE_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?i)/wp-content/uploads/\d{4}/\d{2}/(?:0|999)\.webp$").ok());

#[derive(Clone, Deserialize)]
struct GenreOption {
    name: String,
    path: String,
}

pub struct MeoSua {
    info: SourceInfo,
    net: Net,
    default_base_url: String,
    custom_base_url: Mutex<String>,
    genres: Mutex<Option<Vec<GenreOption>>>,
}

impl MeoSua {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "MeoSua".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("MeoSua ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            default_base_url: BASE_URL.to_owned(),
            custom_base_url: Mutex::new(BASE_URL.to_owned()),
            genres: Mutex::new(None),
        }
    }

    fn base_url(&self) -> String {
        self.custom_base_url
            .lock()
            .map_or_else(|_| self.default_base_url.clone(), |guard| guard.clone())
    }

    fn cached_genres(&self) -> Option<Vec<GenreOption>> {
        self.genres.lock().ok().and_then(|guard| guard.clone())
    }

    fn store_genres(&self, genres: Vec<GenreOption>) {
        if let Ok(mut guard) = self.genres.lock() {
            *guard = Some(genres);
        }
    }

    async fn get_doc(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base =
            Url::parse(&response.url).map_err(|error| SourceError::Other(error.to_string()))?;
        Ok((doc, base))
    }

    async fn load_genres(&self) -> Result<Vec<GenreOption>, SourceError> {
        let (doc, base) = self
            .get_doc(&format!("{}/the-loai/", self.base_url()))
            .await?;
        let selector = parse_selector("a.uk-button[href*='/the-loai/']:not(.uk-disabled)")?;
        let mut genres: Vec<GenreOption> = Vec::new();
        for link in doc.select(&selector) {
            let Some(href) = absolute(&base, link, "href") else {
                continue;
            };
            let path = Url::parse(&href).map_or_else(|_| href.clone(), |url| url.path().to_owned());
            if genres.iter().any(|genre| genre.path == path) {
                continue;
            }
            genres.push(GenreOption {
                name: jsoup_text(link),
                path,
            });
        }
        genres.sort_by(|left, right| left.name.cmp(&right.name));
        self.store_genres(genres.clone());
        Ok(genres)
    }

    async fn fetch_manga_list(&self, path: &str, page: i32) -> Result<MangasPage, SourceError> {
        let url = format!("{}{path}?trang={page}", self.base_url());
        let (doc, base) = self.get_doc(&url).await?;
        parse_list(&doc, &base)
    }

    fn parse_details(doc: &Html, base: &Url, manga: &SManga) -> Result<SManga, SourceError> {
        let title_selector = parse_selector(
            "h2#category-title, section#single-block h2, #single-block h2.uk-margin-remove-top, h2.uk-margin-remove-top",
        )?;
        let title = doc
            .select(&title_selector)
            .next()
            .map(jsoup_text)
            .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))?;
        let thumbnail_selector = parse_selector(".single-thumb img")?;
        let thumbnail_url = doc
            .select(&thumbnail_selector)
            .next()
            .and_then(|img| absolute(base, img, "src"));
        let status_selector = parse_selector(".tab-story [uk-icon='icon: file-edit']")?;
        let status = doc
            .select(&status_selector)
            .next()
            .and_then(|element| element.parent())
            .and_then(ElementRef::wrap)
            .map_or(0, |parent| parse_status(&jsoup_text(parent)));
        let genre_selector = parse_selector(".tab-story a[href*='/the-loai/']")?;
        let raw: Vec<_> = doc.select(&genre_selector).map(jsoup_text).collect();
        let mut genres = Vec::new();
        for genre in raw {
            if !genre.is_empty() && !genres.contains(&genre) {
                genres.push(genre);
            }
        }
        let metadata = metadata(doc, &title)?;

        let summary_selector = parse_selector(".tab-story .hide-long-text p")?;
        let description = doc
            .select(&summary_selector)
            .next()
            .map(jsoup_text)
            .filter(|text| !text.is_empty())
            .or_else(|| summary_after_heading(doc))
            .and_then(|text| {
                let mut builder = ext_common::markdown::MarkdownDescription::default();
                builder.description_text(&text);
                builder.build()
            });
        Ok(SManga {
            url: manga.url.clone(),
            title: Some(title),
            thumbnail_url,
            description,
            genre: None,
            original_language: genres
                .iter()
                .find_map(|v| ext_common::metadata::comic_type_language(v))
                .map(str::to_owned),
            content_rating: genres
                .iter()
                .any(|v| matches!(v.as_str(), "18+" | "Adult" | "Smut" | "Hentai" | "NSFW"))
                .then_some(ext_common::api::ContentRating::Adults),
            genres,
            status,
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: true,
            ..metadata
        })
    }

    async fn fetch_chapters(
        &self,
        manga: &SManga,
        mut chapters: Vec<SChapter>,
        max_page: i32,
    ) -> Result<Vec<SChapter>, SourceError> {
        for page in 2..=max_page {
            let url = format!("{}{}?trang={page}", self.base_url(), manga.url);
            let (doc, page_base) = self.get_doc(&url).await?;
            chapters.extend(parse_chapters(&doc, &page_base)?);
        }
        let mut unique: Vec<SChapter> = Vec::new();
        for chapter in chapters {
            if !unique.iter().any(|seen| seen.url == chapter.url) {
                unique.push(chapter);
            }
        }
        Ok(unique)
    }

    async fn fetch_pages(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, base) = self
            .get_doc(&format!("{}{}", self.base_url(), chapter.url))
            .await?;
        let lock_selector = parse_selector(
            "#view-chapter .lock-card, #view-chapter #unlock-chapter, #view-chapter #xu-lock",
        )?;
        if doc.select(&lock_selector).next().is_some() {
            return Err(SourceError::Other(LOCKED_CHAPTER_MESSAGE.to_owned()));
        }
        let primary_selector = parse_selector("#view-chapter .chapter-content img")?;
        let fallback_selector = parse_selector(".chapter-content img, .view-comic img")?;
        let mut images: Vec<ElementRef> = doc.select(&primary_selector).collect();
        if images.is_empty() {
            images = doc.select(&fallback_selector).collect();
        }
        let urls: Vec<String> = images
            .into_iter()
            .filter_map(|img| image_url(&base, img))
            .filter(|url| {
                !PLACEHOLDER_IMAGE_RE
                    .as_ref()
                    .is_some_and(|regex| regex.is_match(url))
            })
            .collect();
        Ok(urls
            .into_iter()
            .enumerate()
            .map(|(index, url)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(url),
                music_key: None,
            })
            .collect())
    }

    fn build_preferences(&self) -> Vec<Preference> {
        let current = self.base_url();
        vec![Preference::EditTextPreference {
            key: Some(PREF_OVERRIDE_BASE_URL.to_owned()),
            title: Some(PREF_TITLE.to_owned()),
            summary: Some(current.clone()),
            visible: true,
            enabled: true,
            current_value: Some(current),
            default: Some(self.default_base_url.clone()),
            dialog_title: Some(PREF_TITLE.to_owned()),
            dialog_message: Some(PREF_DIALOG_MESSAGE.to_owned()),
            text: None,
        }]
    }
}

fn parse_list(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let mangas = parse_articles(doc, base)?;
    let next_selector = parse_selector(".uk-pagination [uk-pagination-next]")?;
    Ok(MangasPage {
        mangas,
        has_next_page: doc.select(&next_selector).next().is_some(),
    })
}

fn parse_articles(doc: &Html, base: &Url) -> Result<Vec<SManga>, SourceError> {
    let article_selector = parse_selector(MANGA_ARTICLE)?;
    let link_selector = parse_selector("h3 a[href*='/truyen/']")?;
    let img_selector = parse_selector("img")?;
    let mut mangas: Vec<SManga> = Vec::new();
    for element in doc.select(&article_selector) {
        if element.select(&link_selector).next().is_none() {
            continue;
        }
        let Some(manga) = manga_from_element(element, &link_selector, &img_selector, base) else {
            continue;
        };
        if !mangas.iter().any(|seen| seen.url == manga.url) {
            mangas.push(manga);
        }
    }
    Ok(mangas)
}

fn genre_filters(genres: &[GenreOption]) -> Vec<Filter> {
    if genres.is_empty() {
        return Vec::new();
    }
    let mut values = vec!["Tất cả".to_owned()];
    values.extend(genres.iter().map(|genre| genre.name.clone()));
    vec![Filter::Select {
        name: "Thể loại".to_owned(),
        values,
        default: 0,
    }]
}

fn encode_query(value: &str) -> String {
    percent_encoding::utf8_percent_encode(value, QUERY_SET).to_string()
}

fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn jsoup_text(element: ElementRef<'_>) -> String {
    let mut raw = String::new();
    append_text(element, &mut raw);
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn append_text(element: ElementRef<'_>, out: &mut String) {
    for child in element.children() {
        match child.value() {
            Node::Text(text) => out.push_str(&text.text),
            Node::Element(node) => {
                if matches!(node.name(), "script" | "style" | "template" | "noscript") {
                    continue;
                }
                out.push(' ');
                if let Some(child) = ElementRef::wrap(child) {
                    append_text(child, out);
                }
                out.push(' ');
            }
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::ProcessingInstruction(_) => {}
        }
    }
}

fn absolute(base: &Url, element: ElementRef<'_>, attribute: &str) -> Option<String> {
    let value = element.attr(attribute).map(str::trim)?;
    if value.is_empty() {
        return None;
    }
    base.join(value).ok().map(Into::into)
}

fn image_url(base: &Url, element: ElementRef<'_>) -> Option<String> {
    ["data-src", "data-lazy-src", "src"]
        .iter()
        .find_map(|attribute| absolute(base, element, attribute))
}

fn manga_from_element(
    element: ElementRef<'_>,
    link_selector: &Selector,
    img_selector: &Selector,
    base: &Url,
) -> Option<SManga> {
    let link = element.select(link_selector).next()?;
    let href = absolute(base, link, "href")?;
    let manga_url = href.split('?').next().unwrap_or(&href).to_owned();
    let parsed = Url::parse(&manga_url).ok()?;
    let thumbnail_url = element
        .select(img_selector)
        .next()
        .and_then(|img| image_url(base, img));
    Some(SManga {
        url: parsed.path().to_owned(),
        title: Some(jsoup_text(link)),
        thumbnail_url,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        ..SManga::default()
    })
}

fn summary_after_heading(doc: &Html) -> Option<String> {
    let heading_selector = parse_selector(".tab-story h3").ok()?;
    let heading = doc
        .select(&heading_selector)
        .find(|heading| jsoup_text(*heading).to_lowercase().contains("tóm tắt"))?;
    heading
        .next_sibling_element()
        .filter(|sibling| sibling.value().name() == "p")
        .map(jsoup_text)
        .filter(|text| !text.is_empty())
}

fn chapter_pages_max(doc: &Html, base: &Url) -> i32 {
    let Ok(selector) = parse_selector("#chapter-list-tab .uk-pagination a[href*='?trang=']") else {
        return 1;
    };
    doc.select(&selector)
        .filter_map(|link| absolute(base, link, "href"))
        .filter_map(|href| {
            CHAPTER_PAGE_RE
                .as_ref()
                .and_then(|regex| regex.captures(&href))
                .and_then(|captures| captures.get(1))
                .and_then(|value| value.as_str().parse::<i32>().ok())
        })
        .max()
        .unwrap_or(1)
}

fn parse_chapters(doc: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
    let item_selector = parse_selector(CHAPTER_ITEMS)?;
    let link_selector = parse_selector("a.uk-link-toggle")?;
    let title_selector = parse_selector("h4")?;
    let locked_selector = parse_selector("[uk-icon='icon: lock'], .uk-text-danger[uk-icon]")?;
    let date_selector = parse_selector(".uk-article-meta [uk-icon='icon: calendar'] + span")?;
    let mut chapters = Vec::new();
    for element in doc.select(&item_selector) {
        let Some(link) = element.select(&link_selector).next() else {
            continue;
        };
        let Some(chapter_url) = absolute(base, link, "href").filter(|url| !url.is_empty()) else {
            continue;
        };
        let Some(raw_name) = link.select(&title_selector).next().map(jsoup_text) else {
            continue;
        };
        let name = chapter_name(&raw_name);
        let locked = element.select(&locked_selector).next().is_some();
        let date_upload = element
            .select(&date_selector)
            .next()
            .map_or(0, |span| parse_date(&jsoup_text(span)));
        let parsed = Url::parse(&chapter_url).ok();
        chapters.push(SChapter {
            url: parsed.map_or(chapter_url, |url| url.path().to_owned()),
            content_access: if locked {
                ext_common::api::ContentAccess::Locked
            } else {
                ext_common::api::ContentAccess::Open
            },
            name,
            chapter_number: -1.0,
            scanlator: None,
            date_upload,
            memo: serde_json::Map::new(),
            ..Default::default()
        });
    }
    Ok(chapters)
}

fn chapter_name(raw: &str) -> String {
    let Some(found) = CHAPTER_NAME_RE
        .as_ref()
        .and_then(|regex| regex.find(raw))
        .map(|found| found.as_str().to_owned())
    else {
        return raw.to_owned();
    };
    let replaced = CHAPTER_WORD_RE.as_ref().map_or_else(
        || found.clone(),
        |regex| regex.replace_all(&found, "Chap").into_owned(),
    );
    MULTI_SPACE_RE.as_ref().map_or_else(
        || replaced.clone(),
        |regex| regex.replace_all(&replaced, " ").into_owned(),
    )
}

fn metadata(doc: &Html, title: &str) -> Result<SManga, SourceError> {
    let groups = parse_selector("a[href*='/nhom/']")?;
    let block = doc
        .select(&parse_selector("div.uk-margin-small-top")?)
        .find(|v| jsoup_text(*v).contains("Tên khác") || v.select(&groups).next().is_some());
    let mut names = Vec::new();
    let mut alt_titles = Vec::new();
    if let Some(block) = block {
        for name in block.select(&groups).map(jsoup_text) {
            if !name.is_empty() && !names.contains(&name) {
                names.push(name);
            }
        }
        if let Some((_, rest)) = jsoup_text(block).split_once("Tên khác:") {
            for v in rest
                .split_once("Nhóm dịch:")
                .map_or(rest, |p| p.0)
                .split([',', '|'])
                .map(str::trim)
            {
                if !v.is_empty()
                    && v.to_lowercase() != title.to_lowercase()
                    && !alt_titles.iter().any(|t| t == v)
                {
                    alt_titles.push(v.to_owned());
                }
            }
        }
    }
    let meta = doc
        .select(&parse_selector(".uk-text-secondary")?)
        .next()
        .map_or_else(String::new, jsoup_text);
    let votes = doc
        .select(&parse_selector("#vote-desc")?)
        .next()
        .map_or_else(String::new, jsoup_text);
    let rating = Regex::new(r"([0-9]+(?:[.,][0-9]+)?)\s*\(\s*([0-9.,]+)\s*đánh giá\)")
        .ok()
        .and_then(|re| re.captures(&votes))
        .and_then(|c| {
            let score = c.get(1)?.as_str().replace(',', ".").parse().ok()?;
            let count = c.get(2)?.as_str().replace('.', "").parse().ok()?;
            if score > 0. && count > 0 {
                ext_common::metadata::rating_from_scale(score, 5., Some(count))
            } else {
                None
            }
        });
    let views = Regex::new(r"([0-9]+(?:[.,][0-9]+)?)\s*(N|K|M|B)\b")
        .ok()
        .and_then(|re| re.captures(&meta))
        .and_then(|c| {
            let n = c.get(1)?.as_str().replace(',', ".").parse::<f64>().ok()?;
            let scale = match c.get(2)?.as_str() {
                "M" => 1_000_000.,
                "B" => 1_000_000_000.,
                _ => 1000.,
            };
            (n * scale).trunc().to_string().parse().ok()
        });
    let chapters = Regex::new(r"(?i)([0-9.,]+)\s*Chương")
        .ok()
        .and_then(|re| re.captures(&meta))
        .and_then(|c| c.get(1))
        .map(|v| v.as_str().to_owned());
    Ok(SManga {
        alt_titles,
        rating,
        stats: ext_common::api::MangaStats {
            views,
            ..Default::default()
        },
        extra_info: [
            ("Nhóm dịch", Some(names.join(", "))),
            ("Số chương", chapters),
        ]
        .into_iter()
        .filter_map(|(label, value)| {
            Some(ext_common::api::ExtraInfo {
                label: label.into(),
                value: value.filter(|v| !v.trim().is_empty())?,
            })
        })
        .collect(),
        ..SManga::default()
    })
}
fn parse_date(date: &str) -> i64 {
    let offset = FixedOffset::east_opt(HO_CHI_MINH_OFFSET_SECONDS);
    NaiveDate::parse_from_str(date, "%d/%m/%Y")
        .ok()
        .and_then(|date| date.and_hms_opt(0, 0, 0))
        .and_then(|date| offset?.from_local_datetime(&date).earliest())
        .map_or(0, |date| date.timestamp_millis())
}

fn parse_status(status: &str) -> i32 {
    let normalized = status.to_lowercase();
    if normalized.contains("trọn bộ") {
        COMPLETED
    } else if normalized.contains("đang tiến hành") {
        ONGOING
    } else {
        0
    }
}

#[async_trait]
impl Source for MeoSua {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        if let Some(genres) = self.cached_genres() {
            return Ok(genre_filters(&genres));
        }
        let _preload = self.load_genres().await;
        Ok(vec![Filter::Header {
            name: FILTER_HINT.to_owned(),
        }])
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
        {
            let sanitized = if text.trim().is_empty() {
                Some(self.default_base_url.clone())
            } else {
                http_url(&text).map(|url| sanitize_origin(&url))
            };
            if let Some(next) = sanitized
                && let Ok(mut guard) = self.custom_base_url.lock()
            {
                *guard = next;
            }
        }
        Ok(self.build_preferences())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.fetch_manga_list("/xem-nhieu-nhat/", page).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.fetch_manga_list("/truyen-moi-cap-nhat/", page).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if !query.trim().is_empty() {
            let url = format!("{}/?s={}", self.base_url(), encode_query(query));
            let (doc, base) = self.get_doc(&url).await?;
            return Ok(MangasPage {
                mangas: parse_articles(&doc, &base)?,
                has_next_page: false,
            });
        }
        let genres = self.cached_genres().unwrap_or_default();
        let state = filters
            .iter()
            .find(|change| change.position == 0)
            .and_then(|change| change.select_state)
            .and_then(|state| usize::try_from(state).ok());
        if let Some(path) = state
            .and_then(|state| state.checked_sub(1))
            .and_then(|index| genres.get(index))
            .map(|genre| genre.path.clone())
        {
            return self.fetch_manga_list(&path, page).await;
        }
        self.fetch_manga_list("/truyen-moi-cap-nhat/", page).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        _fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (details, initial_chapters, max_page) = {
            let (doc, base) = self
                .get_doc(&format!("{}{}", self.base_url(), manga.url))
                .await?;
            let details = Self::parse_details(&doc, &base, &manga)?;
            let initial = parse_chapters(&doc, &base)?;
            let max_page = chapter_pages_max(&doc, &base);
            (details, initial, max_page)
        };
        let chapters = if fetch_chapters {
            self.fetch_chapters(&manga, initial_chapters, max_page)
                .await?
        } else {
            chapters
        };
        Ok(MangaUpdate {
            manga: details,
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
        let manga_url = manga.map(|manga| format!("{base}{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{base}{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        self.fetch_pages(chapter).await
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
        let url = self.image_url(page).await?;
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

fn http_url(value: &str) -> Option<Url> {
    let url = Url::parse(value.trim()).ok()?;
    matches!(url.scheme(), "http" | "https").then_some(url)
}

fn sanitize_origin(url: &Url) -> String {
    let scheme = url.scheme();
    let host = url.host_str().unwrap_or_default();
    let default_port = if scheme == "https" { 443 } else { 80 };
    let port = url.port();
    match port {
        Some(port) if port != default_port => format!("{scheme}://{host}:{port}"),
        _ => format!("{scheme}://{host}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chapter_names_take_the_first_chapter_mention() {
        assert_eq!(chapter_name("CHAP 120 - something"), "Chap 120");
        assert_eq!(chapter_name("Chap 5.5"), "Chap 5.5");
        assert_eq!(chapter_name("No number"), "No number");
    }

    #[test]
    fn dates_use_the_vietnam_timezone() {
        assert_eq!(parse_date("02/05/2024"), 1_714_582_800_000);
        assert_eq!(parse_date("not a date"), 0);
    }

    #[test]
    fn statuses_match_the_vietnamese_labels() {
        assert_eq!(parse_status("Trọn bộ"), COMPLETED);
        assert_eq!(parse_status("Đang tiến hành"), ONGOING);
        assert_eq!(parse_status("Khác"), 0);
    }

    #[test]
    fn custom_urls_keep_only_the_origin() {
        let url = Url::parse("https://example.org:8443/some/path?x=1").unwrap();
        assert_eq!(sanitize_origin(&url), "https://example.org:8443");
        let url = Url::parse("http://example.org:80/").unwrap();
        assert_eq!(sanitize_origin(&url), "http://example.org");
    }

    #[test]
    fn placeholders_are_recognised() {
        let regex = PLACEHOLDER_IMAGE_RE.as_ref().unwrap();
        assert!(regex.is_match("https://meosua.org/wp-content/uploads/2024/05/0.webp"));
        assert!(regex.is_match("https://meosua.org/wp-content/uploads/2024/05/999.WEBP"));
        assert!(!regex.is_match("https://meosua.org/wp-content/uploads/2024/05/120.1.jpg"));
    }
}
