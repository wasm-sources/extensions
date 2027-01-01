mod flight;
mod html;
#[cfg(target_arch = "wasm32")]
mod wasm;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html};
use serde_json::{Map, Value};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::html::{abs_url, doc_base_url, jsoup_text, parse_selector};

pub type Clock = std::sync::Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://yiff-comics.com";
const SOURCE_ID: i64 = 8_728_786_976_342_675_797;
const COMPLETED: i32 = 2;
const ORIENTATIONS: &[&str] = &["Straight", "Gay", "Lesbian", "Futa", "Trans"];
const FILTER_HINT: &str = "Tap 'Reset' to load filters";
const SEARCH_HINT: &str =
    "The site lists one of these at a time: text search first, then orientation, tag and character";
const TAGS_HINT: &str = "Tap 'Reset' to load tags and characters";

pub struct YiffComics {
    info: SourceInfo,
    net: Net,
    _now: Clock,
}

impl YiffComics {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Yiff Comics (unoriginal)".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("Yiff Comics (unoriginal) ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            _now: now,
        }
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}{}", manga.url)
    }

    fn chapter_url(chapter: &SChapter) -> String {
        format!("{BASE_URL}{}", chapter.url)
    }

    fn site_url(path: &str) -> Result<Url, SourceError> {
        let base = Url::parse(BASE_URL)
            .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?;
        base.join(path)
            .map_err(|error| SourceError::Other(format!("invalid path {path}: {error}")))
    }

    async fn get_doc(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = doc_base_url(&doc, &response.url)?;
        Ok((doc, base))
    }

    async fn get_comic_list(&self, url: &Url, page: i32) -> Result<MangasPage, SourceError> {
        let mut page_url = url.clone();
        if page > 1 {
            page_url
                .query_pairs_mut()
                .append_pair("page", &page.to_string());
        }
        let (doc, base) = self.get_doc(page_url.as_str()).await?;
        let mangas = parse_comic_list(&doc, &base)?;
        let next_sel = parse_selector("a[aria-label='Next page']")?;
        Ok(MangasPage {
            mangas,
            has_next_page: doc.select(&next_sel).next().is_some(),
        })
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

fn parse_comic_list(doc: &Html, base: &Url) -> Result<Vec<SManga>, SourceError> {
    let image_sel = parse_selector("img")?;
    let paragraph_sel = parse_selector("p")?;
    let mut mangas = Vec::new();
    for anchor in doc.select(&parse_selector("main a[href^='/yiff/']")?) {
        let Some(image) = anchor.select(&image_sel).next() else {
            continue;
        };
        let title = anchor
            .select(&paragraph_sel)
            .next()
            .map(jsoup_text)
            .ok_or_else(|| SourceError::Other("missing manga title".to_owned()))?;
        mangas.push(SManga {
            url: strip_domain(&abs_url(base, anchor, "href")),
            title: Some(title),
            thumbnail_url: Some(abs_url(base, image, "src")),
            ..SManga::default()
        });
    }
    Ok(mangas)
}

fn strip_domain(url: &str) -> String {
    url.strip_prefix(BASE_URL).unwrap_or(url).to_owned()
}

fn joined_texts<'a>(elements: impl Iterator<Item = ElementRef<'a>>) -> Option<String> {
    let mut unique: Vec<String> = Vec::new();
    for text in elements.map(jsoup_text) {
        if !unique.contains(&text) {
            unique.push(text);
        }
    }
    if unique.is_empty() {
        None
    } else {
        Some(unique.join(", "))
    }
}

struct Reader {
    prefix: String,
    files: Vec<String>,
}

fn reader_from_value(value: &Value) -> Option<Reader> {
    let prefix = value.get("prefix")?.as_str()?.to_owned();
    let pages = value.get("pages")?.as_array()?;
    let files = pages
        .iter()
        .map(|page| page.get("m")?.as_str().map(str::to_owned))
        .collect::<Option<Vec<_>>>()?;
    Some(Reader { prefix, files })
}

fn find_reader(doc: &Html) -> Option<Reader> {
    let payloads = flight::extract(doc);
    let found = payloads.find(&|map: &Map<String, Value>| {
        map.get("prefix").is_some_and(Value::is_string)
            && map.get("pages").is_some_and(Value::is_array)
    })?;
    reader_from_value(&found)
}

fn reader_from_memo(memo: &Map<String, Value>) -> Option<Reader> {
    reader_from_value(&Value::Object(memo.clone()))
}

fn reader_memo(reader: &Reader) -> Map<String, Value> {
    let pages: Vec<Value> = reader
        .files
        .iter()
        .map(|file| {
            let mut page = Map::new();
            page.insert("m".to_owned(), Value::String(file.clone()));
            Value::Object(page)
        })
        .collect();
    let mut memo = Map::new();
    memo.insert("prefix".to_owned(), Value::String(reader.prefix.clone()));
    memo.insert("pages".to_owned(), Value::Array(pages));
    memo
}

fn parse_date(datetime: Option<&str>) -> i64 {
    datetime
        .and_then(|value| chrono::DateTime::parse_from_rfc3339(value).ok())
        .map_or(0, |date| date.timestamp_millis())
}

fn orientation(state: i32) -> Option<String> {
    usize::try_from(state)
        .ok()
        .and_then(|index| index.checked_sub(1))
        .and_then(|index| ORIENTATIONS.get(index))
        .map(|name| name.to_lowercase())
}

fn build_filters() -> Vec<Filter> {
    vec![
        Filter::Header {
            name: SEARCH_HINT.to_owned(),
        },
        Filter::Select {
            name: "Orientation".to_owned(),
            values: std::iter::once("Any".to_owned())
                .chain(ORIENTATIONS.iter().map(|name| (*name).to_owned()))
                .collect(),
            default: 0,
        },
        Filter::Header {
            name: TAGS_HINT.to_owned(),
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
impl Source for YiffComics {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(build_filters())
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
        let url = Url::parse(BASE_URL)
            .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?;
        self.get_comic_list(&url, page).await
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let orientation = filters
            .iter()
            .find(|change| change.position == 1)
            .and_then(|change| change.select_state)
            .and_then(orientation);
        let url = if !query.trim().is_empty() {
            let mut url = Self::site_url("search/")?;
            url.query_pairs_mut().append_pair("q", query.trim());
            url
        } else if let Some(orientation) = orientation {
            Self::site_url(&format!("orientation/{orientation}/"))?
        } else {
            Url::parse(BASE_URL)
                .map_err(|error| SourceError::Other(format!("invalid base url: {error}")))?
        };
        self.get_comic_list(&url, page).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (doc, _base) = self.get_doc(&Self::manga_url(&manga)).await?;
        let article_sel = parse_selector("article")?;
        let article = doc
            .select(&article_sel)
            .next()
            .ok_or_else(|| SourceError::Other("missing article".to_owned()))?;
        let reader = find_reader(&doc)
            .ok_or_else(|| SourceError::Other("missing reader data".to_owned()))?;
        let artists = joined_texts(article.select(&parse_selector("a[href^='/artist/']")?));
        let title = article
            .select(&parse_selector("h1")?)
            .next()
            .map(jsoup_text)
            .ok_or_else(|| SourceError::Other("missing title".to_owned()))?;
        let thumbnail_url = doc
            .select(&parse_selector("meta[property='og:image']")?)
            .next()
            .and_then(|meta| meta.attr("content"))
            .map(str::to_owned);
        let genre = joined_texts(article.select(&parse_selector(
            "a[href^='/orientation/'], a[href^='/genre/']",
        )?));
        let description = format!("{} pages", reader.files.len());
        let date_upload = parse_date(
            article
                .select(&parse_selector("header time")?)
                .next()
                .and_then(|time| time.attr("datetime")),
        );
        let details = SManga {
            url: manga.url.clone(),
            title: Some(title),
            thumbnail_url,
            author: artists.clone(),
            artist: artists,
            genre,
            description: Some(description),
            status: COMPLETED,
            update_strategy: UpdateStrategy::OnlyFetchOnce,
            initialized: true,
            ..SManga::default()
        };
        let chapter = SChapter {
            url: manga.url,
            name: "Chapter".to_owned(),
            chapter_number: -1.0,
            date_upload,
            memo: reader_memo(&reader),
            ..SChapter::default()
        };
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
        Ok((
            manga.map(Self::manga_url),
            chapters
                .iter()
                .map(|chapter| Some(Self::chapter_url(chapter)))
                .collect(),
        ))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let reader = reader_from_memo(&chapter.memo)
            .ok_or_else(|| SourceError::Other("missing reader memo".to_owned()))?;
        Ok(reader
            .files
            .iter()
            .enumerate()
            .map(|(index, file)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(format!("{}{file}", reader.prefix)),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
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

    #[test]
    fn orientations_skip_the_any_option() {
        assert_eq!(orientation(0), None);
        assert_eq!(orientation(1).as_deref(), Some("straight"));
        assert_eq!(orientation(5).as_deref(), Some("trans"));
        assert_eq!(orientation(6), None);
    }

    #[test]
    fn reader_memo_round_trips() {
        let reader = Reader {
            prefix: "https://cdn/p00".to_owned(),
            files: vec!["1.webp".to_owned(), "2.webp".to_owned()],
        };
        let memo = reader_memo(&reader);
        let restored = reader_from_memo(&memo).unwrap();
        assert_eq!(restored.prefix, reader.prefix);
        assert_eq!(restored.files, reader.files);
    }

    #[test]
    fn distinct_genres_keep_one_entry() {
        let doc = Html::parse_fragment(
            "<article><a href='/genre/x'>x</a><a href='/genre/x'>x</a><a href='/orientation/straight/'>Straight</a></article>",
        );
        let article = doc.root_element();
        let genre = joined_texts(
            article
                .select(&parse_selector("a[href^='/orientation/'], a[href^='/genre/']").unwrap()),
        );
        assert_eq!(genre.as_deref(), Some("x, Straight"));
    }

    #[test]
    fn dates_are_parsed_from_rfc3339() {
        assert_eq!(parse_date(Some("1970-01-01T00:00:01.500Z")), 1500);
        assert_eq!(parse_date(None), 0);
        assert_eq!(parse_date(Some("not a date")), 0);
    }
}
