#[cfg(target_arch = "wasm32")]
mod wasm;

mod html;

use std::fmt::Write as _;
use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, SortSelection, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::Html;
use serde::Deserialize;
use serde_json::{Map, Value};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::html::{
    abs_url, attr_or_null, elements_text, jsoup_text, last_segment, parse_local_date,
    parse_selector, parse_url, text_or_null,
};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://toonlook.com";
const FILTER_HINT: &str = "Tap 'Reset' to load filters";

const SORT_POSITION: i32 = 0;
const STATUS_POSITION: i32 = 1;
const GENRE_POSITION: i32 = 2;

const STATUS_OPTIONS: &[(&str, Option<&str>)] = &[
    ("All Status", None),
    ("Ongoing", Some("ongoing")),
    ("Completed", Some("completed")),
    ("Hiatus", Some("hiatus")),
    ("Dropped", Some("dropped")),
];

const SORT_OPTIONS: &[(&str, &str)] = &[
    ("Latest Release", "latest"),
    ("New Manhwa", "new"),
    ("A-Z", "az"),
    ("Rating", "rating"),
    ("Bookmarks", "bookmarks"),
    ("Daily Views", "daily_top"),
    ("Weekly Views", "weekly_top"),
    ("Monthly Views", "monthly_top"),
    ("Yearly Views", "yearly_top"),
    ("All-time Views", "all_top"),
];

const POPULAR_SORT: usize = 5;
const LATEST_SORT: usize = 0;

static CHAPTER_DATA_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"chapterData\s*=\s*(\{.*?\})\s*;").ok());

#[derive(Deserialize)]
struct ChapterData {
    base: String,
    lang: String,
    data: String,
    #[serde(rename = "imageScramble")]
    image_scramble: Option<ImageScramble>,
}

#[derive(Deserialize)]
struct ImageScramble {
    #[serde(default)]
    enabled: bool,
    #[serde(default = "default_strip_height")]
    strip_height: i32,
    salt: String,
}

fn default_strip_height() -> i32 {
    500
}

#[derive(Deserialize)]
struct PageItem {
    src: String,
}

pub struct ToonLook {
    info: SourceInfo,
    net: Net,
}

impl ToonLook {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        let id = match lang {
            "en" => 8_320_348_786_843_379_620,
            "zh" => 5_303_680_762_449_162_883,
            _ => 5_739_821_732_870_359_662,
        };
        Self {
            info: SourceInfo {
                id,
                name: "ToonLook".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("ToonLook ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    fn lang(&self) -> &str {
        &self.info.lang
    }

    async fn get_doc(&self, url: String) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = parse_url(&response.url)?;
        Ok((doc, base))
    }

    async fn search_page(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
        sort_default: usize,
    ) -> Result<MangasPage, SourceError> {
        let url = search_url(page, query, filters, sort_default)?;
        let (doc, base) = self.get_doc(url).await?;
        self.parse_mangas_page(&doc, &base)
    }

    fn parse_mangas_page(&self, doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
        let items = parse_selector(".manga-item")?;
        let chinese_flag = parse_selector("img.mangora-flag--card[alt=中文]")?;
        let next = parse_selector("a.next")?;
        let mut mangas = Vec::new();
        for item in doc.select(&items) {
            if self.lang() == "zh" && item.select(&chinese_flag).next().is_none() {
                continue;
            }
            mangas.push(manga_from_element(item, base)?);
        }
        Ok(MangasPage {
            mangas,
            has_next_page: doc.select(&next).next().is_some(),
        })
    }

    fn parse_manga_details(doc: &Html, base: &Url, slug: &str) -> Result<SManga, SourceError> {
        let title_selector = parse_selector(".manga-titles h1")?;
        let title = doc
            .select(&title_selector)
            .next()
            .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))?;
        let mut manga = SManga {
            url: slug.to_owned(),
            title: Some(jsoup_text(title)),
            status: status_of(doc)?,
            ..SManga::default()
        };
        let cover = parse_selector("img[src*='/img/cover/']")?;
        manga.thumbnail_url = doc
            .select(&cover)
            .next()
            .map(|image| abs_url(base, image, "src"));

        manga.alt_titles = text_or_null(doc.select(&parse_selector(".manga-titles h2")?).next())
            .map_or_else(Vec::new, |s| s.split(", ").map(str::to_owned).collect());
        manga.description = Some(description(doc)?);
        manga.genre = optional_list(doc, ".manga-genres a")?;
        manga.author = optional_list(
            doc,
            "div.items-start a[rel=tag][href*='/manga-author/'] > span:first-child",
        )?;
        manga.artist = optional_list(
            doc,
            "div.items-start a[rel=tag][href*='/artist/'] > span:first-child",
        )?;
        manga.memo = related_memo(doc, base)?;
        manga.initialized = true;
        Ok(manga)
    }

    fn parse_chapter_list(&self, doc: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
        let items = parse_selector("a.chapter-item")?;
        let mut chapters = Vec::new();
        if self.lang() != "all" {
            for item in doc.select(&items) {
                if languages(item).contains(&self.lang()) {
                    chapters.push(chapter_from_element(item, base, self.lang())?);
                }
            }
            return Ok(chapters);
        }
        for item in doc.select(&items) {
            for chapter_lang in title_languages(item) {
                chapters.push(chapter_from_element(item, base, &chapter_lang)?);
            }
        }
        Ok(chapters)
    }

    async fn gallery_doc(&self, slug: &str) -> Result<(Html, Url), SourceError> {
        self.get_doc(format!("{BASE_URL}/manhwa/{slug}/")).await
    }
}

fn languages(element: scraper::ElementRef<'_>) -> Vec<&str> {
    element
        .attr("data-langs")
        .unwrap_or_default()
        .split(' ')
        .collect()
}

fn title_languages(element: scraper::ElementRef<'_>) -> Vec<String> {
    let languages = languages(element);
    let keys: Vec<String> = languages
        .iter()
        .map(|language| format!("data-title-{language}"))
        .collect();
    let mut titles: Vec<String> = element
        .value()
        .attrs()
        .filter_map(|(name, _)| {
            let position = keys.iter().position(|key| key == name)?;
            languages
                .get(position)
                .map(|language| (*language).to_owned())
        })
        .collect();
    titles.reverse();
    titles
}

fn chapter_from_element(
    element: scraper::ElementRef<'_>,
    base: &Url,
    chapter_lang: &str,
) -> Result<SChapter, SourceError> {
    let slug = last_segment(&abs_url(base, element, "href"))?;
    let name_selector = parse_selector(".chapter-item__name")?;
    let date_selector = parse_selector(".chapter-item__date")?;
    let name = attr_or_null(element, &format!("data-title-{chapter_lang}"))
        .or_else(|| text_or_null(element.select(&name_selector).next()))
        .ok_or_else(|| SourceError::Other("missing chapter name".to_owned()))?;
    let date = element
        .select(&date_selector)
        .next()
        .map_or_else(String::new, jsoup_text);
    Ok(SChapter {
        url: format!("{slug}?lang={chapter_lang}"),
        name,
        chapter_number: -1.0,
        scanlator: None,
        date_upload: parse_local_date(&date),
        memo: Map::new(),
        ..Default::default()
    })
}

fn manga_from_element(element: scraper::ElementRef<'_>, base: &Url) -> Result<SManga, SourceError> {
    let links = parse_selector("a.manga-item__link")?;
    let images = parse_selector("img.manga-item__img-inner")?;
    let link = element
        .select(&links)
        .next()
        .ok_or_else(|| SourceError::Other("missing manga link".to_owned()))?;
    Ok(SManga {
        url: last_segment(&abs_url(base, link, "href"))?,
        title: Some(jsoup_text(link)),
        thumbnail_url: element
            .select(&images)
            .next()
            .map(|image| abs_url(base, image, "src")),
        ..SManga::default()
    })
}

fn description(doc: &Html) -> Result<String, SourceError> {
    let content = parse_selector(".manga-desc__content")?;
    let alternative = parse_selector(".manga-titles h2")?;
    let mut description = doc
        .select(&content)
        .next()
        .map_or_else(String::new, jsoup_text);
    if let Some(titles) = text_or_null(doc.select(&alternative).next()) {
        if !description.is_empty() {
            description.push_str("\n\n");
        }
        description.push_str("Alternative Titles:\n");
        for title in titles.split(", ") {
            let _formatted = writeln!(description, "- {title}");
        }
    }
    Ok(description)
}

fn optional_list(doc: &Html, css: &str) -> Result<Option<String>, SourceError> {
    let selector = parse_selector(css)?;
    let text = elements_text(doc.select(&selector));
    Ok((!text.is_empty()).then_some(text))
}

fn status_of(doc: &Html) -> Result<i32, SourceError> {
    let selector = parse_selector(".manga-status[data-status]")?;
    let status = doc
        .select(&selector)
        .next()
        .and_then(|element| element.attr("data-status"))
        .unwrap_or_default()
        .to_lowercase();
    Ok(match status.as_str() {
        "ongoing" => 1,
        "completed" => 2,
        "hiatus" => 3,
        "dropped" => 7,
        _ => 0,
    })
}

fn related_memo(doc: &Html, base: &Url) -> Result<Map<String, Value>, SourceError> {
    let selector = parse_selector("#relatedMangaSection .manga-item")?;
    let related: Vec<Value> = doc
        .select(&selector)
        .map(|item| {
            let manga = manga_from_element(item, base);
            match manga {
                Ok(manga) => serde_json::json!({
                    "url": manga.url,
                    "title": manga.title.unwrap_or_default(),
                    "thumbnailUrl": manga.thumbnail_url,
                }),
                Err(_) => Value::Null,
            }
        })
        .filter(|value| !value.is_null())
        .collect();
    let mut memo = Map::new();
    memo.insert("relatedMangas".to_owned(), Value::Array(related));
    Ok(memo)
}

fn genre_slug(filters: &[FilterChange]) -> Option<String> {
    let state = select_state(filters, GENRE_POSITION).unwrap_or(0);
    (state > 0).then(|| state.to_string())
}

fn status_value(filters: &[FilterChange]) -> Option<&'static str> {
    let state = select_state(filters, STATUS_POSITION).unwrap_or(0);
    STATUS_OPTIONS
        .get(usize::try_from(state).unwrap_or(0))
        .and_then(|(_, value)| *value)
}

fn select_state(filters: &[FilterChange], position: i32) -> Option<i32> {
    filters
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
}

fn sort_selection(filters: &[FilterChange], default_index: usize) -> (usize, bool) {
    let selection = filters
        .iter()
        .find(|change| change.position == SORT_POSITION)
        .and_then(|change| change.sort_state);
    let index = selection
        .and_then(|selection| usize::try_from(selection.index).ok())
        .unwrap_or(default_index);
    (
        index,
        selection.is_some_and(|selection| selection.ascending),
    )
}

fn search_url(
    page: i32,
    query: &str,
    filters: &[FilterChange],
    sort_default: usize,
) -> Result<String, SourceError> {
    let mut segments: Vec<String> = Vec::new();
    let mut pairs: Vec<(String, String)> = Vec::new();
    if query.trim().is_empty() {
        let (index, ascending) = sort_selection(filters, sort_default);
        let sort_by = SORT_OPTIONS.get(index).map_or(
            SORT_OPTIONS
                .get(sort_default)
                .ok_or_else(|| SourceError::Other("invalid SORT_OPTIONS index".to_owned()))?
                .1,
            |(_, value)| *value,
        );
        segments.push("manhwa".to_owned());
        if let Some(genre) = genre_slug(filters) {
            pairs.push(("genre".to_owned(), genre));
        }
        if let Some(status) = status_value(filters) {
            pairs.push(("status".to_owned(), status.to_owned()));
        }
        pairs.push(("sortby".to_owned(), sort_by.to_owned()));
        if ascending {
            pairs.push(("order".to_owned(), "asc".to_owned()));
        }
    } else {
        pairs.push(("s".to_owned(), query.to_owned()));
    }
    if page > 1 {
        segments.push("page".to_owned());
        segments.push(page.to_string());
        segments.push(String::new());
    }

    let mut url = parse_url(BASE_URL)?;
    {
        let mut path = url
            .path_segments_mut()
            .map_err(|()| SourceError::Other("invalid base url".to_owned()))?;
        path.pop_if_empty();
        for segment in &segments {
            path.push(segment);
        }
    }
    if !pairs.is_empty() {
        url.set_query(Some(&encode_pairs(&pairs)));
    }
    Ok(url.to_string())
}

fn encode_pairs(pairs: &[(String, String)]) -> String {
    let encoded: Vec<String> = pairs
        .iter()
        .map(|(key, value)| format!("{}={}", encode_query(key), encode_query(value)))
        .collect();
    encoded.join("&")
}

fn encode_query(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 8);
    for c in value.chars() {
        if c.is_ascii_alphanumeric() || "-._~*+".contains(c) {
            out.push(c);
        } else {
            let mut buffer = [0u8; 4];
            for byte in c.encode_utf8(&mut buffer).as_bytes() {
                let _formatted = write!(out, "%{byte:02X}");
            }
        }
    }
    out
}

fn manga_url(manga: &SManga) -> String {
    format!("{BASE_URL}/manhwa/{}/", manga.url)
}

fn chapter_url(chapter: &SChapter, lang: &str) -> Result<String, SourceError> {
    let mut url = parse_url(&format!("{BASE_URL}/{}", chapter.url))?;
    let pairs: Vec<(String, String)> = url
        .query_pairs()
        .map(|(key, value)| (key.into_owned(), value.into_owned()))
        .collect();
    let chapter_lang = if lang == "all" {
        pairs
            .iter()
            .find(|(key, _)| key == "lang")
            .map(|(_, value)| value.clone())
            .ok_or_else(|| SourceError::Other("missing chapter language".to_owned()))?
    } else {
        lang.to_owned()
    };
    let mut replaced = false;
    let mut out_pairs: Vec<(String, String)> = Vec::with_capacity(pairs.len() + 1);
    for (key, value) in pairs {
        if key == "lang" {
            out_pairs.push((key, chapter_lang.clone()));
            replaced = true;
        } else {
            out_pairs.push((key, value));
        }
    }
    if !replaced {
        out_pairs.push(("lang".to_owned(), chapter_lang));
    }
    url.set_query(Some(&encode_pairs(&out_pairs)));
    Ok(url.to_string())
}

fn filter_list() -> Vec<Filter> {
    vec![
        Filter::Sort {
            name: "Sort".to_owned(),
            values: SORT_OPTIONS
                .iter()
                .map(|(name, _)| (*name).to_owned())
                .collect(),
            default: Some(SortSelection {
                index: 5,
                ascending: false,
            }),
        },
        Filter::Select {
            name: "Status".to_owned(),
            values: STATUS_OPTIONS
                .iter()
                .map(|(name, _)| (*name).to_owned())
                .collect(),
            default: 0,
        },
        Filter::Select {
            name: "Genre".to_owned(),
            values: vec!["All".to_owned()],
            default: 0,
        },
        Filter::Separator {
            name: String::new(),
        },
        Filter::Header {
            name: FILTER_HINT.to_owned(),
        },
    ]
}

#[async_trait]
impl Source for ToonLook {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(filter_list())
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

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.search_page(page, "", &[], POPULAR_SORT).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.search_page(page, "", &[], LATEST_SORT).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        self.search_page(page, query, filters, POPULAR_SORT).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let slug = manga.url.clone();
        let (doc, base) = self.gallery_doc(&slug).await?;
        let mut details = Self::parse_manga_details(&doc, &base, &slug)?;
        if self.lang() == "all" {
            details.language = ext_common::metadata::to_manga_language(
                doc.select(&parse_selector("a.chapter-item")?)
                    .flat_map(languages),
            );
        }
        let chapters = self.parse_chapter_list(&doc, &base)?;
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
        let manga_url = manga.map(manga_url);
        let mut chapter_urls = Vec::with_capacity(chapters.len());
        for chapter in chapters {
            chapter_urls.push(Some(chapter_url(chapter, self.lang())?));
        }
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, _base) = self.get_doc(chapter_url(chapter, self.lang())?).await?;
        let scripts = parse_selector("script")?;
        let script = doc
            .select(&scripts)
            .map(|script| script.text().collect::<String>())
            .find(|text| text.contains("chapterData"))
            .ok_or_else(|| SourceError::Other("Could not find chapter data".to_owned()))?;
        let json = CHAPTER_DATA_RE
            .as_ref()
            .and_then(|regex| regex.captures(&script))
            .and_then(|captures| captures.get(1))
            .map(|found| found.as_str())
            .ok_or_else(|| SourceError::Other("Could not parse chapter data".to_owned()))?;
        let data: ChapterData =
            serde_json::from_str(json).map_err(|error| SourceError::Other(error.to_string()))?;
        let encoded: String = data.data.chars().filter(|c| !c.is_whitespace()).collect();
        let decoded = STANDARD
            .decode(encoded.as_bytes())
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let items: Vec<PageItem> = serde_json::from_slice(&decoded)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let scrambled = data.image_scramble.filter(|scramble| scramble.enabled);
        Ok(items
            .iter()
            .enumerate()
            .map(|(index, item)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(format!(
                    "{}/{}{}",
                    data.base,
                    item.src,
                    scrambled.as_ref().map_or_else(String::new, |scramble| {
                        format!(
                            "#scramble={},{},{}",
                            data.lang, scramble.strip_height, scramble.salt
                        )
                    })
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

#[cfg(test)]
mod tests {
    use super::*;

    fn change(position: i32, select: Option<i32>, sort: Option<(usize, bool)>) -> FilterChange {
        FilterChange {
            position,
            select_state: select,
            sort_state: sort.map(|(index, ascending)| SortSelection {
                index: i32::try_from(index).unwrap_or(0),
                ascending,
            }),
            ..FilterChange::default()
        }
    }

    #[test]
    fn popular_and_latest_urls_use_their_sort() {
        assert_eq!(
            search_url(1, "", &[], POPULAR_SORT).unwrap(),
            "https://toonlook.com/manhwa?sortby=daily_top"
        );
        assert_eq!(
            search_url(1, "", &[], LATEST_SORT).unwrap(),
            "https://toonlook.com/manhwa?sortby=latest"
        );
        assert_eq!(
            search_url(2, "", &[], POPULAR_SORT).unwrap(),
            "https://toonlook.com/manhwa/page/2/?sortby=daily_top"
        );
    }

    #[test]
    fn searches_use_the_s_parameter() {
        assert_eq!(
            search_url(1, "love", &[], POPULAR_SORT).unwrap(),
            "https://toonlook.com/?s=love"
        );
        assert_eq!(
            search_url(2, "love", &[], POPULAR_SORT).unwrap(),
            "https://toonlook.com/page/2/?s=love"
        );
    }

    #[test]
    fn sort_status_and_order_follow_the_filters() {
        let filters = vec![change(0, None, Some((2, false))), change(1, Some(2), None)];
        assert_eq!(
            search_url(1, "", &filters, POPULAR_SORT).unwrap(),
            "https://toonlook.com/manhwa?status=completed&sortby=az"
        );
        let filters = vec![change(0, None, Some((3, true)))];
        assert_eq!(
            search_url(1, "", &filters, POPULAR_SORT).unwrap(),
            "https://toonlook.com/manhwa?sortby=rating&order=asc"
        );
    }

    #[test]
    fn all_language_chapters_list_every_title_newest_attribute_first() {
        let html = r#"<a class="chapter-item" data-langs="en zh" data-title-en="Chapter 101" data-title-zh="第 101 話" data-title-ko="Chapter 101" href="https://toonlook.com/x/29-chapter-101/">x</a>"#;
        let doc = Html::parse_document(html);
        let selector = parse_selector("a.chapter-item").unwrap();
        let item = doc.select(&selector).next().unwrap();
        assert_eq!(
            title_languages(item),
            vec!["zh".to_owned(), "en".to_owned()]
        );
    }

    #[test]
    fn chapter_urls_carry_the_source_language() {
        let chapter = SChapter {
            url: "29-chapter-101?lang=zh".to_owned(),
            ..SChapter::default()
        };
        assert_eq!(
            chapter_url(&chapter, "en").unwrap(),
            "https://toonlook.com/29-chapter-101?lang=en"
        );
        assert_eq!(
            chapter_url(&chapter, "all").unwrap(),
            "https://toonlook.com/29-chapter-101?lang=zh"
        );
    }
}
