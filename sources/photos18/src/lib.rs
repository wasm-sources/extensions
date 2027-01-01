#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html, Node, Selector};
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://www.photos18.com";
const SOURCE_ID: i64 = 225_835_804_698_740_720;
const SOURCE_NAME: &str = "Photos18";
const PREF_ZH_HANT: &str = "ZH_HANT";
const FILTER_FETCH_HINT: &str = "Tap 'Reset' to load filters";
const SORT_VALUES: &[&str; 5] = &["created", "hits", "views", "score", "likes"];
const SORT_LABELS: &[&str] = &["Latest", "Popular", "Trend", "Recommended", "Best"];
const DEFAULT_SORT: usize = 2;

struct Prefs {
    zh_hant: bool,
}

pub struct Photos18 {
    info: SourceInfo,
    net: Net,
    prefs: Mutex<Prefs>,
    categories: Mutex<Option<Vec<(String, String)>>>,
}

impl Photos18 {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: SOURCE_NAME.to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: true,
                display_name: format!("{SOURCE_NAME} ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            prefs: Mutex::new(Prefs { zh_hant: false }),
            categories: Mutex::new(None),
        }
    }

    fn use_trad(&self) -> bool {
        self.prefs.lock().is_ok_and(|prefs| prefs.zh_hant)
    }

    fn base_url_with_lang(&self) -> String {
        if self.use_trad() {
            BASE_URL.to_owned()
        } else {
            format!("{BASE_URL}/zh-hans")
        }
    }

    async fn get_doc(&self, url: String) -> Result<Html, SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        Ok(Html::parse_document(&response.text()))
    }

    async fn fetch_list(&self, url: String) -> Result<MangasPage, SourceError> {
        let doc = self.get_doc(url).await?;
        parse_manga_list(&doc)
    }

    fn cached_categories(&self) -> Option<Vec<(String, String)>> {
        self.categories.lock().ok().and_then(|guard| guard.clone())
    }

    async fn categories(&self) -> Result<Vec<(String, String)>, SourceError> {
        if let Some(categories) = self.cached_categories() {
            return Ok(categories);
        }
        let doc = self
            .get_doc(format!("{}/", self.base_url_with_lang()))
            .await?;
        let categories = parse_categories(&doc)?;
        if let Ok(mut guard) = self.categories.lock() {
            *guard = Some(categories.clone());
        }
        Ok(categories)
    }

    async fn category_value(&self, filters: &[FilterChange]) -> Result<String, SourceError> {
        let state = filters
            .iter()
            .find(|change| change.position == 1)
            .and_then(|change| change.select_state)
            .and_then(|state| usize::try_from(state).ok())
            .unwrap_or(0);
        if state == 0 {
            return Ok(String::new());
        }
        let categories = self.categories().await?;
        Ok(categories
            .get(state - 1)
            .map_or_else(String::new, |(_, value)| value.clone()))
    }

    fn preferences_list(&self) -> Vec<Preference> {
        vec![Preference::SwitchPreference {
            key: Some(PREF_ZH_HANT.to_owned()),
            title: Some("Use Traditional Chinese".to_owned()),
            summary: None,
            visible: true,
            enabled: true,
            current_value: Some(self.use_trad()),
            default: false,
        }]
    }
}

fn sort_state(filters: &[FilterChange]) -> usize {
    filters
        .iter()
        .find(|change| change.position == 0)
        .and_then(|change| change.select_state)
        .and_then(|state| usize::try_from(state).ok())
        .unwrap_or(DEFAULT_SORT)
}

fn sort_value(state: usize) -> &'static str {
    SORT_VALUES
        .get(state)
        .copied()
        .unwrap_or(SORT_VALUES[DEFAULT_SORT])
}

fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn normalise_whitespace(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut last_was_whitespace = false;
    for character in text.chars() {
        if matches!(character, ' ' | '\t' | '\n' | '\r' | '\u{c}') {
            if last_was_whitespace {
                continue;
            }
            out.push(' ');
            last_was_whitespace = true;
        } else {
            out.push(character);
            last_was_whitespace = false;
        }
    }
    out
}

fn own_text(el: ElementRef<'_>) -> String {
    let mut raw = String::new();
    for child in el.children() {
        match child.value() {
            Node::Text(text) => raw.push_str(&text.text),
            Node::Element(element) if element.name() == "br" => raw.push(' '),
            Node::Document
            | Node::Fragment
            | Node::Doctype(_)
            | Node::Comment(_)
            | Node::Element(_)
            | Node::ProcessingInstruction(_) => {}
        }
    }
    normalise_whitespace(&raw)
        .trim_matches(|character: char| character <= ' ')
        .to_owned()
}

fn parse_manga_list(doc: &Html) -> Result<MangasPage, SourceError> {
    let videos_sel = parse_selector("#videos")?;
    let card_sel = parse_selector(".card-body")?;
    let link_sel = parse_selector("a")?;
    let img_sel = parse_selector("img")?;
    let label_sel = parse_selector("label")?;
    let next_sel = parse_selector(".next")?;
    let videos = doc
        .select(&videos_sel)
        .next()
        .ok_or_else(|| SourceError::Other("missing #videos".to_owned()))?;
    let mut mangas = Vec::new();
    for card in videos.children().filter_map(ElementRef::wrap) {
        let card_body = card
            .select(&card_sel)
            .next()
            .ok_or_else(|| SourceError::Other("missing .card-body".to_owned()))?;
        let link = card_body
            .select(&link_sel)
            .next()
            .ok_or_else(|| SourceError::Other("missing link".to_owned()))?;
        let href = link.attr("href").unwrap_or_default();
        let url = href.strip_prefix("/zh-hans").unwrap_or(href).to_owned();
        let thumbnail_url = card
            .select(&img_sel)
            .next()
            .map(|img| format!("{BASE_URL}{}", img.attr("src").unwrap_or_default()));
        let genre = card_body.select(&label_sel).next().map(own_text);
        mangas.push(SManga {
            url,
            title: Some(own_text(link)),
            genre,
            status: 2,
            thumbnail_url,
            update_strategy: UpdateStrategy::AlwaysUpdate,
            initialized: true,
            ..SManga::default()
        });
    }
    let is_last_page = doc
        .select(&next_sel)
        .next()
        .is_none_or(|next| next.value().classes().any(|class| class == "disabled"));
    Ok(MangasPage {
        mangas,
        has_next_page: !is_last_page,
    })
}

fn parse_categories(doc: &Html) -> Result<Vec<(String, String)>, SourceError> {
    let list_sel = parse_selector("#w2")?;
    let link_sel = parse_selector("a")?;
    let list = doc
        .select(&list_sel)
        .next()
        .ok_or_else(|| SourceError::Other("missing #w2".to_owned()))?;
    let mut categories = Vec::new();
    for item in list.children().filter_map(ElementRef::wrap) {
        let text: String = item.text().collect();
        let name = text
            .split(" (")
            .next()
            .unwrap_or_default()
            .trim()
            .to_owned();
        let value = item
            .select(&link_sel)
            .next()
            .and_then(|link| link.attr("href"))
            .map_or_else(String::new, |href| {
                href.rsplit('/').next().unwrap_or_default().to_owned()
            });
        categories.push((name, value));
    }
    Ok(categories)
}

#[async_trait]
impl Source for Photos18 {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Select {
                name: "Sort by".to_owned(),
                values: SORT_LABELS
                    .iter()
                    .map(|label| (*label).to_owned())
                    .collect(),
                default: i32::try_from(DEFAULT_SORT).unwrap_or(0),
            },
            Filter::Separator {
                name: String::new(),
            },
            Filter::Header {
                name: FILTER_FETCH_HINT.to_owned(),
            },
        ])
    }

    async fn preferences(&self) -> Result<Vec<Preference>, SourceError> {
        Ok(self.preferences_list())
    }

    async fn set_preference(
        &self,
        position: usize,
        value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        if position == 0
            && let PrefValue::Bool(value) = value
            && let Ok(mut prefs) = self.prefs.lock()
        {
            prefs.zh_hant = value;
        }
        Ok(self.preferences_list())
    }

    async fn popular(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.fetch_list(format!(
            "{}/sort/views?page={page}",
            self.base_url_with_lang()
        ))
        .await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.fetch_list(format!("{}/?page={page}", self.base_url_with_lang()))
            .await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let category = self.category_value(filters).await?;
        let mut url = Url::parse(&self.base_url_with_lang())
            .map_err(|error| SourceError::Other(error.to_string()))?;
        url.query_pairs_mut()
            .append_pair("q", query)
            .append_pair("page", &page.to_string())
            .append_pair("sort", sort_value(sort_state(filters)))
            .append_pair("category_id", &category);
        self.fetch_list(url.into()).await
    }

    async fn manga_update(
        &self,
        mut manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let chapter = SChapter {
            url: manga.url.clone(),
            name: "Gallery".to_owned(),
            chapter_number: 0.0,
            ..SChapter::default()
        };
        manga.initialized = true;
        Ok(MangaUpdate {
            manga,
            chapters: vec![chapter],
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
        let doc = self.get_doc(format!("{BASE_URL}{}", chapter.url)).await?;
        let content_sel = parse_selector("#content")?;
        let img_sel = parse_selector("img")?;
        let content = doc
            .select(&content_sel)
            .next()
            .ok_or_else(|| SourceError::Other("missing #content".to_owned()))?;
        Ok(content
            .select(&img_sel)
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: image.attr("src").map(str::to_owned),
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
        let fetched = self
            .net
            .send(Request::get(&url))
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

    #[test]
    fn own_text_skips_nested_elements() {
        let doc =
            Html::parse_fragment("<a href=\"/zh-hans/v/gqxz3\">Title \u{3000}  <b>bold</b></a>");
        let link = doc.select(&parse_selector("a").unwrap()).next().unwrap();
        assert_eq!(own_text(link), "Title \u{3000}");
    }

    #[test]
    fn sorts_fall_back_to_the_default() {
        assert_eq!(sort_value(0), "created");
        assert_eq!(sort_value(DEFAULT_SORT), "views");
        assert_eq!(sort_value(usize::MAX), "views");
    }

    #[test]
    fn the_list_strips_the_language_prefix_from_urls() {
        let doc = Html::parse_fragment(
            r#"<div id="videos">
                <div class="card">
                    <img src="/images/node/0/97.avif?1">
                    <div class="card-body"><a href="/zh-hans/v/GQXZ3">Title</a><div><label>Genre</label></div></div>
                </div>
            </div>"#,
        );
        let page = parse_manga_list(&doc).unwrap();
        assert!(!page.has_next_page || page.mangas.len() == 1);
        assert_eq!(page.mangas.first().unwrap().url, "/v/GQXZ3");
        assert_eq!(page.mangas.first().unwrap().title.as_deref(), Some("Title"));
        assert_eq!(
            page.mangas.first().unwrap().thumbnail_url.as_deref(),
            Some("https://www.photos18.com/images/node/0/97.avif?1")
        );
        assert_eq!(page.mangas.first().unwrap().genre.as_deref(), Some("Genre"));
    }

    #[test]
    fn categories_take_their_value_from_the_last_path_segment() {
        let doc = Html::parse_fragment(
            r#"<div id="w2"><div><a href="/zh-hans/cat/11">欧美写真 (12)</a></div></div>"#,
        );
        assert_eq!(
            parse_categories(&doc).unwrap(),
            vec![("欧美写真".to_owned(), "11".to_owned())]
        );
    }
}
