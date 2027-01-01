#[cfg(target_arch = "wasm32")]
mod wasm;

use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::{ElementRef, Html, Selector};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://cosplayrule34.com";
const SOURCE_ID: i64 = 8_633_420_017_329_212_941;
const ALBUM_ID: &str = "albumId";
const OWNER_ID: &str = "ownerId";
const TOTAL_PHOTOS: &str = "totalPhotos";
const DOWNLOAD: &str = "download";
const DOWNLOAD_ID: &str = "downloadId";
const DEVICE: &str = "mobile";

static COVER_RE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"url\((.+?)\)").ok());
static CONSTANT_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r#"const (\w+) = ("(?:[^"\\]|\\.)*"|\d+);"#).ok());
static SPACES: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\s{2,}").ok());

const CATEGORIES: &[(&str, Option<&str>)] = &[
    ("All", None),
    ("Cosplay", Some("cosplay")),
    ("Asian", Some("asian")),
    ("Onlyfans", Some("thots")),
    ("TikTok", Some("tiktok")),
    ("Art", Some("art")),
    ("Celebs", Some("celebs")),
    ("Erotic", Some("erotic")),
    ("Tattoo", Some("tattoo")),
    ("Dark", Some("dark")),
    ("Fitness", Some("fitness")),
    ("Porno", Some("porno")),
    ("Amateur", Some("amateur")),
];

#[derive(Serialize)]
struct PhotosBody {
    album_id: String,
    owner_id: String,
    download: i64,
    download_id: i64,
    offset: i64,
    limit: i64,
}

#[derive(Deserialize)]
struct PhotosDto {
    photos: Vec<PhotoDto>,
}

#[derive(Deserialize)]
struct PhotoDto {
    html: String,
}

pub struct CosplayRule34 {
    info: SourceInfo,
    net: Net,
    page_sizes: Mutex<HashMap<String, usize>>,
}

impl CosplayRule34 {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "CosplayRule34".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("CosplayRule34 ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            page_sizes: Mutex::new(HashMap::new()),
        }
    }

    fn list_url(path: &[&str], page: Option<i32>) -> Result<Url, SourceError> {
        let mut url =
            Url::parse(BASE_URL).map_err(|error| SourceError::Other(error.to_string()))?;
        {
            let mut segments = url
                .path_segments_mut()
                .map_err(|()| SourceError::Other("invalid base url".to_owned()))?;
            for segment in path {
                segments.push(segment);
            }
        }
        {
            let mut query = url.query_pairs_mut();
            if let Some(page) = page {
                query.append_pair("page", &page.to_string());
            }
            query.append_pair("device", DEVICE);
        }
        Ok(url)
    }

    async fn fetch_list(&self, path: &[&str], page: i32) -> Result<MangasPage, SourceError> {
        let url = Self::list_url(path, Some(page))?;
        let response = self.net.send(Request::get(url.as_str())).await?.success()?;
        let base =
            Url::parse(&response.url).map_err(|error| SourceError::Other(error.to_string()))?;
        let doc = Html::parse_document(&response.text());
        let mangas = parse_cards(&doc, &base)?;
        let list = Self::list_url(path, None)?.as_str().to_owned();
        let next = doc
            .select(&parse_selector("a.next")?)
            .next()
            .and_then(|link| link.attr("href"))
            .is_some_and(|href| href.ends_with(&format!("page={}", page + 1)));
        let threshold = {
            let mut sizes = self
                .page_sizes
                .lock()
                .map_err(|_error| SourceError::Other("page size lock poisoned".to_owned()))?;
            if page == 1 && next {
                sizes.insert(list.clone(), mangas.len());
            }
            sizes.get(&list).copied().unwrap_or(0)
        };
        Ok(MangasPage {
            has_next_page: next && !mangas.is_empty() && mangas.len() >= threshold,
            mangas,
        })
    }

    async fn get_post(&self, id: &str) -> Result<Html, SourceError> {
        let response = self
            .net
            .send(Request::get(format!("{BASE_URL}/post/{id}")))
            .await?
            .success()?;
        Ok(Html::parse_document(&response.text()))
    }
}

fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn jsoup_text(element: ElementRef<'_>) -> String {
    element
        .text()
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn parse_cards(doc: &Html, base: &Url) -> Result<Vec<SManga>, SourceError> {
    let cards = parse_selector("div.grid-item")?;
    let links = parse_selector("a[href]")?;
    let mut mangas = Vec::new();
    for card in doc.select(&cards) {
        let Some(link) = card.select(&links).find(|link| {
            link.attr("href")
                .is_some_and(|href| href.starts_with("/post/"))
        }) else {
            continue;
        };
        let href = link.attr("href").unwrap_or_default();
        let thumbnail_url = card
            .attr("style")
            .and_then(|style| COVER_RE.as_ref()?.captures(style))
            .and_then(|captures| captures.get(1))
            .map(|url| {
                base.join(url.as_str())
                    .map_or_else(|_| url.as_str().to_owned(), Into::into)
            });
        mangas.push(SManga {
            url: href.rsplit('/').next().unwrap_or_default().to_owned(),
            title: Some(jsoup_text(link)),
            artist: None,
            author: None,
            description: None,
            genre: None,
            status: 0,
            thumbnail_url,
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: false,
            memo: Map::new(),
            ..Default::default()
        });
    }
    Ok(mangas)
}

fn constants(doc: &Html) -> Result<HashMap<String, String>, SourceError> {
    let selector = parse_selector("script")?;
    let script = doc
        .select(&selector)
        .map(|script| script.text().collect::<String>())
        .find(|text| text.contains("const albumId"))
        .ok_or_else(|| SourceError::Other("No constants in the post".to_owned()))?;
    let mut constants = HashMap::new();
    if let Some(regex) = CONSTANT_RE.as_ref() {
        for captures in regex.captures_iter(&script) {
            let (Some(name), Some(value)) = (captures.get(1), captures.get(2)) else {
                continue;
            };
            constants.insert(name.as_str().to_owned(), decode_value(value.as_str()));
        }
    }
    Ok(constants)
}

fn decode_value(raw: &str) -> String {
    if raw.starts_with('"') {
        serde_json::from_str::<String>(raw).unwrap_or_else(|_| raw.to_owned())
    } else {
        raw.to_owned()
    }
}

fn required<'a>(constants: &'a HashMap<String, String>, key: &str) -> Result<&'a str, SourceError> {
    constants
        .get(key)
        .map(String::as_str)
        .ok_or_else(|| SourceError::Other(format!("Missing constant {key}")))
}

fn each_text(doc: &Html, selector: &Selector, prefix: &[&str]) -> Vec<String> {
    let mut values: Vec<String> = Vec::new();
    for element in doc.select(selector) {
        let href = element.attr("href").unwrap_or_default();
        if !prefix.iter().any(|prefix| href.starts_with(prefix)) {
            continue;
        }
        let text = jsoup_text(element);
        if !text.is_empty() && !values.contains(&text) {
            values.push(text);
        }
    }
    values
}

fn joined(values: &[String]) -> Option<String> {
    if values.is_empty() {
        None
    } else {
        Some(values.join(", "))
    }
}

fn to_smanga(
    doc: &Html,
    id: &str,
    constants: &HashMap<String, String>,
) -> Result<SManga, SourceError> {
    let title = required(constants, "title")?;
    let title = SPACES.as_ref().map_or_else(
        || title.to_owned(),
        |regex| regex.replace_all(title, " ").into_owned(),
    );
    let owner_id = required(constants, OWNER_ID)?;
    let album_id = required(constants, ALBUM_ID)?;
    let buttons = parse_selector("a.btn[href]")?;
    let author = joined(&each_text(doc, &buttons, &["/model/"]));
    let genre = joined(&each_text(doc, &buttons, &["/cosplay/", "/fandom/"]));
    let description = doc
        .select(&parse_selector(".accordion-body")?)
        .next()
        .map(jsoup_text);
    Ok(SManga {
        url: id.to_owned(),
        title: Some(title),
        artist: None,
        author,
        description,
        genre,
        status: 2,
        thumbnail_url: Some(format!(
            "{BASE_URL}/images/albums/{owner_id}/{album_id}.webp"
        )),
        update_strategy: UpdateStrategy::OnlyFetchOnce,
        initialized: false,
        memo: Map::new(),
        ..Default::default()
    })
}

fn memo_value(chapter: &SChapter, key: &str) -> Option<Value> {
    chapter.memo.get(key).cloned()
}

fn memo_int(chapter: &SChapter, key: &str) -> Option<i64> {
    memo_value(chapter, key).and_then(|value| value.as_i64())
}

fn memo_string(chapter: &SChapter, key: &str) -> Option<String> {
    memo_value(chapter, key).and_then(|value| value.as_str().map(str::to_owned))
}

fn select_state(filters: &[FilterChange], position: i32) -> usize {
    filters
        .iter()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .unwrap_or(0)
}

#[async_trait]
impl Source for CosplayRule34 {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Header {
                name: "The category is ignored when searching".to_owned(),
            },
            Filter::Select {
                name: "Category".to_owned(),
                values: CATEGORIES
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
            },
        ])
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
        self.fetch_list(&["top"], page).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.fetch_list(&[], page).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let trimmed = query.trim();
        if !trimmed.is_empty() {
            return self.fetch_list(&["search", trimmed], page).await;
        }
        let category = CATEGORIES
            .get(select_state(filters, 1))
            .and_then(|(_, value)| *value);
        match category {
            Some(category) => self.fetch_list(&["category", category], page).await,
            None => self.fetch_list(&[], page).await,
        }
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let doc = self.get_post(&manga.url).await?;
        let constants = constants(&doc)?;
        let mut memo = Map::new();
        memo.insert(
            ALBUM_ID.to_owned(),
            Value::from(required(&constants, ALBUM_ID)?),
        );
        memo.insert(
            OWNER_ID.to_owned(),
            Value::from(required(&constants, OWNER_ID)?),
        );
        memo.insert(
            TOTAL_PHOTOS.to_owned(),
            Value::from(parse_int(required(&constants, TOTAL_PHOTOS)?)?),
        );
        memo.insert(
            DOWNLOAD.to_owned(),
            Value::from(parse_int(required(&constants, DOWNLOAD)?)?),
        );
        memo.insert(
            DOWNLOAD_ID.to_owned(),
            Value::from(parse_int(required(&constants, DOWNLOAD_ID)?)?),
        );
        let chapter = SChapter {
            url: manga.url.clone(),
            name: "Gallery".to_owned(),
            chapter_number: -1.0,
            scanlator: None,
            date_upload: 0,
            memo,
            ..Default::default()
        };
        let mut details = to_smanga(&doc, &manga.url, &constants)?;
        details.initialized = true;
        Ok(MangaUpdate {
            manga: details,
            chapters: vec![chapter],
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|manga| format!("{BASE_URL}/post/{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}/post/{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let album_id = memo_string(chapter, ALBUM_ID)
            .ok_or_else(|| SourceError::Other("Missing chapter album".to_owned()))?;
        let owner_id = memo_string(chapter, OWNER_ID)
            .ok_or_else(|| SourceError::Other("Missing chapter owner".to_owned()))?;
        let limit = memo_int(chapter, TOTAL_PHOTOS)
            .ok_or_else(|| SourceError::Other("Missing chapter photo count".to_owned()))?;
        let body = PhotosBody {
            album_id,
            owner_id,
            download: memo_int(chapter, DOWNLOAD).unwrap_or(1),
            download_id: memo_int(chapter, DOWNLOAD_ID).unwrap_or(0),
            offset: 0,
            limit,
        };
        let body =
            serde_json::to_vec(&body).map_err(|error| SourceError::Other(error.to_string()))?;
        let chapter_url = format!("{BASE_URL}/post/{}", chapter.url);
        let request = Request::post(format!("{BASE_URL}/cms/load-more-photos.php"), body)
            .header("Content-Type", "application/json; charset=utf-8")
            .header("X-Requested-With", "XMLHttpRequest")
            .header("Referer", chapter_url);
        let response = self.net.send(request).await?.success()?;
        let photos: PhotosDto = serde_json::from_slice(&response.body)
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let base = Url::parse(BASE_URL).map_err(|error| SourceError::Other(error.to_string()))?;
        let selector = parse_selector("a[data-fancybox]")?;
        let mut urls: Vec<String> = photos
            .photos
            .iter()
            .filter_map(|photo| {
                let fragment = Html::parse_fragment(&photo.html);
                let href = fragment.select(&selector).next()?.attr("href")?;
                Some(base.join(href).map_or_else(|_| href.to_owned(), Into::into))
            })
            .collect();
        urls.sort_by(|left, right| left.len().cmp(&right.len()).then_with(|| left.cmp(right)));
        Ok(urls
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

    async fn image_url(&self, _page: &Page) -> Result<String, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = match &page.image_url {
            Some(url) if !url.is_empty() => url.clone(),
            _ => return Err(SourceError::Unsupported),
        };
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

fn parse_int(raw: &str) -> Result<i64, SourceError> {
    raw.parse::<i64>()
        .map_err(|error| SourceError::Other(error.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn list_urls_carry_the_page_and_device() {
        assert_eq!(
            CosplayRule34::list_url(&["top"], Some(1)).unwrap().as_str(),
            "https://cosplayrule34.com/top?page=1&device=mobile"
        );
        assert_eq!(
            CosplayRule34::list_url(&[], Some(2)).unwrap().as_str(),
            "https://cosplayrule34.com/?page=2&device=mobile"
        );
        assert_eq!(
            CosplayRule34::list_url(&["category", "cosplay"], Some(1))
                .unwrap()
                .as_str(),
            "https://cosplayrule34.com/category/cosplay?page=1&device=mobile"
        );
    }

    #[test]
    fn constants_decode_json_strings_and_numbers() {
        let html = concat!(
            "<html><body><script>",
            "const totalPhotos = 56;\n",
            "const albumId = \"282852958\";\n",
            "const ownerId = \"-196439351\";\n",
            "const title = \"Yuzuki 13\";\n",
            "const quoted = \"say \\\"hi\\\"\";\n",
            "</script></body></html>",
        );
        let doc = Html::parse_document(html);
        let constants = constants(&doc).unwrap();
        assert_eq!(constants.get("totalPhotos").map(String::as_str), Some("56"));
        assert_eq!(
            constants.get("ownerId").map(String::as_str),
            Some("-196439351")
        );
        assert_eq!(
            constants.get("title").map(String::as_str),
            Some("Yuzuki 13")
        );
        assert_eq!(
            constants.get("quoted").map(String::as_str),
            Some("say \"hi\"")
        );
    }

    #[test]
    fn cards_come_from_the_grid_and_the_cover_out_of_the_style() {
        let html = concat!(
            "<html><body>",
            "<div class=\"grid-item\" style=\"background-image: url(https://site/images/a.webp);\">",
            "<a href=\"/post/63830\">Yuzuki  13</a>",
            "</div>",
            "<div class=\"grid-item\"><a href=\"/model/x\">No post</a></div>",
            "</body></html>",
        );
        let doc = Html::parse_document(html);
        let base = Url::parse(BASE_URL).unwrap();
        let mangas = parse_cards(&doc, &base).unwrap();
        assert_eq!(mangas.len(), 1);
        assert_eq!(mangas.first().unwrap().url, "63830");
        assert_eq!(mangas.first().unwrap().title.as_deref(), Some("Yuzuki 13"));
        assert_eq!(
            mangas.first().unwrap().thumbnail_url.as_deref(),
            Some("https://site/images/a.webp")
        );
    }

    #[test]
    fn photo_names_are_sorted_by_length_then_text() {
        let mut names = vec!["b".to_owned(), "aa".to_owned(), "a".to_owned()];
        names.sort_by(|left, right| left.len().cmp(&right.len()).then_with(|| left.cmp(right)));
        assert_eq!(names, vec!["a", "b", "aa"]);
    }
}
