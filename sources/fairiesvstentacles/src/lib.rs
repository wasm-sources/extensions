mod html;
mod text;

#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::html::{abs_url, doc_base_url, jsoup_text, parse_selector};
use crate::text::create_url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://eldrikdgt.com";
const HOME_URL: &str = "https://eldrikdgt.com/fvt/latest/";
const SOURCE_ID: i64 = 5_546_045_359_057_470_664;
const NAME: &str = "Fairies vs Tentacles";
const AUTHOR: &str = "Eldrik";
const COMIC_URL: &str = "/fvt/main/";
const QUESTIONS_URL: &str = "/fvt/qna/";
const SHOW_NOTES_KEY: &str = "showAuthorsNotes";
const NOTES_TITLE: &str = "Author's notes";

pub struct Fairiesvstentacles {
    info: SourceInfo,
    net: Net,
    show_notes: Mutex<bool>,
}

impl Fairiesvstentacles {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: NAME.to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: true,
                display_name: format!("{NAME} ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(HOME_URL.to_owned()),
            },
            net,
            show_notes: Mutex::new(false),
        }
    }

    fn shows_notes(&self) -> bool {
        self.show_notes.lock().is_ok_and(|guard| *guard)
    }

    fn entries() -> Vec<SManga> {
        vec![Self::comic(), Self::questions()]
    }

    fn comic() -> SManga {
        SManga {
            url: COMIC_URL.to_owned(),
            title: Some(NAME.to_owned()),
            author: Some(AUTHOR.to_owned()),
            artist: Some(AUTHOR.to_owned()),
            description: Some(
                "A silly comic about sexy fairies and naughty tentacles by eldrik aethervial."
                    .to_owned(),
            ),
            status: 1,
            thumbnail_url: Some(format!("{BASE_URL}/fvt/wp-content/uploads/page-00.jpg")),
            update_strategy: UpdateStrategy::AlwaysUpdate,
            ..SManga::default()
        }
    }

    fn questions() -> SManga {
        SManga {
            url: QUESTIONS_URL.to_owned(),
            title: Some("Fairies vs Tentacles: Character Questions".to_owned()),
            author: Some(AUTHOR.to_owned()),
            artist: Some(AUTHOR.to_owned()),
            description: Some(
                "Readers' questions to the characters of Fairies vs Tentacles.".to_owned(),
            ),
            status: 1,
            thumbnail_url: Some(format!("{BASE_URL}/fvt/wp-content/uploads/question-1.jpg")),
            update_strategy: UpdateStrategy::AlwaysUpdate,
            ..SManga::default()
        }
    }

    async fn get_doc(&self, url: String) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = doc_base_url(&doc, &response.url)?;
        Ok((doc, base))
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Request::get(url))
            .await?
            .success()?
            .into_fetched())
    }

    fn get_manga_by_url(url: &Url) -> Option<SManga> {
        let base = Url::parse(BASE_URL).ok()?;
        if base.host_str() != url.host_str() {
            return None;
        }
        let segments: Vec<String> = url
            .path_segments()
            .map_or_else(Vec::new, |segments| segments.map(str::to_owned).collect());
        if segments.first().map(String::as_str) != Some("fvt") {
            return None;
        }
        match segments.get(1).map(String::as_str) {
            Some("main" | "latest") => Some(Self::comic()),
            Some("qna" | "questions") => Some(Self::questions()),
            _ => None,
        }
    }
}

fn parse_chapters(doc: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
    let mut chapters = Vec::new();
    for option in doc.select(&parse_selector("option[data-webcomic-url]")?) {
        let url = abs_url(base, option, "data-webcomic-url");
        let path = Url::parse(&url).map_or_else(|_| url.clone(), |parsed| parsed.path().to_owned());
        chapters.push(SChapter {
            url: path,
            name: jsoup_text(option),
            chapter_number: -1.0,
            date_upload: 0,
            scanlator: None,
            memo: serde_json::Map::new(),
            ..Default::default()
        });
    }
    Ok(chapters)
}

fn outer_html(element: ElementRef<'_>) -> String {
    let name = element.value().name();
    let mut out = format!("<{name}");
    for (attribute, value) in element.value().attrs() {
        out.push(' ');
        out.push_str(attribute);
        out.push_str("=\"");
        out.push_str(&value.replace('&', "&amp;").replace('"', "&quot;"));
        out.push('"');
    }
    out.push('>');
    out.push_str(&element.inner_html());
    out.push_str("</");
    out.push_str(name);
    out.push('>');
    out
}

#[async_trait]
impl Source for Fairiesvstentacles {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(Vec::new())
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(vec![Preference::SwitchPreference {
            key: Some(SHOW_NOTES_KEY.to_owned()),
            title: Some("Show author's notes".to_owned()),
            summary: Some("Adds the text under a comic page as a page after it".to_owned()),
            visible: true,
            enabled: true,
            current_value: Some(self.shows_notes()),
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
            && let Ok(mut guard) = self.show_notes.lock()
        {
            *guard = show;
        }
        self.preferences().await
    }

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Ok(MangasPage {
            mangas: Self::entries(),
            has_next_page: false,
        })
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn search(
        &self,
        _page: i32,
        query: &str,
        _filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if let Some(url) = query_is_url(query) {
            return Ok(match Self::get_manga_by_url(&url) {
                Some(manga) => MangasPage {
                    mangas: vec![manga],
                    has_next_page: false,
                },
                None => MangasPage::default(),
            });
        }
        let needle = query.to_lowercase();
        let mangas = Self::entries()
            .into_iter()
            .filter(|manga| {
                manga
                    .title
                    .as_deref()
                    .unwrap_or_default()
                    .to_lowercase()
                    .contains(&needle)
            })
            .collect();
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        _fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let mut details = if manga.url == QUESTIONS_URL {
            Self::questions()
        } else {
            Self::comic()
        };
        details.initialized = true;
        if !fetch_chapters {
            return Ok(MangaUpdate {
                manga: details,
                chapters,
                related: None,
            });
        }
        let (doc, base) = self.get_doc(format!("{BASE_URL}{}", manga.url)).await?;
        Ok(MangaUpdate {
            manga: details,
            chapters: parse_chapters(&doc, &base)?,
            related: None,
        })
    }

    async fn urls(
        &self,
        manga: Option<&SManga>,
        chapters: &[SChapter],
    ) -> Result<(Option<String>, Vec<Option<String>>), SourceError> {
        let manga_url = manga.map(|manga| format!("{BASE_URL}{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (doc, base) = self.get_doc(format!("{BASE_URL}{}", chapter.url)).await?;
        let notes = doc
            .select(&parse_selector("div.entry > p")?)
            .collect::<Vec<_>>();
        let mut urls: Vec<String> = doc
            .select(&parse_selector("div.webcomic-media img")?)
            .map(|image| abs_url(&base, image, "src"))
            .collect();
        let notes_text = notes
            .iter()
            .map(|note| jsoup_text(*note))
            .collect::<Vec<_>>()
            .join(" ");
        if !notes_text.trim().is_empty() && self.shows_notes() {
            urls.push(create_url(
                NOTES_TITLE,
                &notes
                    .iter()
                    .map(|note| outer_html(*note))
                    .collect::<String>(),
            ));
        }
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
        let url = match &page.image_url {
            Some(url) if !url.is_empty() => url.clone(),
            _ => self.image_url(page).await?,
        };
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

fn query_is_url(query: &str) -> Option<Url> {
    Url::parse(query)
        .ok()
        .filter(|url| matches!(url.scheme(), "http" | "https"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manga_url(raw: &str) -> Option<String> {
        Fairiesvstentacles::get_manga_by_url(&Url::parse(raw).unwrap()).map(|manga| manga.url)
    }

    #[test]
    fn deeplinks_resolve_to_the_two_comics() {
        assert_eq!(
            manga_url("https://eldrikdgt.com/fvt/main/"),
            Some(COMIC_URL.to_owned())
        );
        assert_eq!(
            manga_url("https://eldrikdgt.com/fvt/latest/page-3/"),
            Some(COMIC_URL.to_owned())
        );
        assert_eq!(
            manga_url("https://eldrikdgt.com/fvt/questions/"),
            Some(QUESTIONS_URL.to_owned())
        );
        assert_eq!(manga_url("https://eldrikdgt.com/fvt/characters/amy/"), None);
        assert_eq!(manga_url("https://example.com/fvt/main/"), None);
    }

    #[test]
    fn only_http_urls_are_treated_as_deeplinks() {
        assert!(query_is_url("https://eldrikdgt.com/fvt/main/").is_some());
        assert!(query_is_url("love").is_none());
        assert!(query_is_url("fvt main").is_none());
    }

    #[test]
    fn info_matches_the_extension() {
        let source = Fairiesvstentacles::new("en", Net::Tape("unused".into()), Arc::new(|| 0));
        assert_eq!(source.info().id, SOURCE_ID);
        assert!(source.info().is_configurable);
        assert_eq!(source.info().home_url.as_deref(), Some(HOME_URL));
    }
}
