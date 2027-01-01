#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::{Arc, LazyLock, Mutex};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request, Response};
use scraper::{ElementRef, Html, Selector};
use tokio::sync::mpsc::Sender;
use url::Url;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://rookie.shonenjump.com";
const SOURCE_ID: i64 = 4_194_563_020_378_281_165;
const DESKTOP_USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/153.0.0.0 Safari/537.36";

const GENRES: &[(&str, &str)] = &[
    ("TOP", ""),
    ("バトル", "1"),
    ("ファンタジー", "2"),
    ("学園・スポーツ", "3"),
    ("ラブコメ", "4"),
    ("コメディ・ギャグ", "6"),
    ("ミステリー・ホラー", "7"),
    ("その他", "8"),
];

static NEXT_PAGE_KEY: LazyLock<Mutex<Option<String>>> = LazyLock::new(|| Mutex::new(None));

pub struct JumpRookie {
    info: SourceInfo,
    net: Net,
}

impl JumpRookie {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Jump Rookie!".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Jump Rookie! ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    fn desktop_get(url: &str) -> Request {
        Request::get(url).header("User-Agent", DESKTOP_USER_AGENT)
    }

    fn next_page_key() -> Option<String> {
        NEXT_PAGE_KEY.lock().ok().and_then(|key| key.clone())
    }

    fn set_next_page_key(key: Option<String>) {
        if let Ok(mut slot) = NEXT_PAGE_KEY.lock() {
            *slot = key;
        }
    }

    async fn get_series_list(
        &self,
        page: i32,
        category: Option<&str>,
    ) -> Result<MangasPage, SourceError> {
        if page == 1 {
            Self::set_next_page_key(None);
        }
        let mut url = Url::parse(&format!("{BASE_URL}/api/media/series_list"))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair("type", "popular");
            if let Some(category) = category.filter(|category| !category.is_empty()) {
                pairs.append_pair("category", category);
            }
            if let Some(key) = Self::next_page_key() {
                pairs.append_pair("key", &key);
            }
        }
        let response = self
            .net
            .send(Self::desktop_get(url.as_str()))
            .await?
            .success()?;
        let next_key = header_value(&response, "Tky-Link-Rel-Next")
            .and_then(|next| query_param(BASE_URL, next, "key"));
        Self::set_next_page_key(next_key.clone());
        let doc = Html::parse_document(&response.text());
        let mangas = parse_series(&doc, &response.url)?;
        Ok(MangasPage {
            mangas,
            has_next_page: next_key.is_some(),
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

fn selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn normalise_whitespace(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut after_space = true;
    for ch in text.chars() {
        if matches!(ch, ' ' | '\t' | '\n' | '\r' | '\x0C' | '\u{A0}') {
            if !after_space {
                out.push(' ');
            }
            after_space = true;
        } else {
            out.push(ch);
            after_space = false;
        }
    }
    if out.ends_with(' ') {
        out.pop();
    }
    out
}

fn jsoup_text(element: ElementRef<'_>) -> String {
    let raw: String = element.text().collect();
    normalise_whitespace(&raw)
}

fn abs_url(base: &Url, element: ElementRef<'_>, attr: &str) -> String {
    match element.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).map_or_default(Into::into),
        _ => String::new(),
    }
}

fn strip_domain(raw_url: &str) -> String {
    Url::parse(raw_url).map_or_else(
        |_| raw_url.to_owned(),
        |parsed| {
            let mut out = parsed.path().to_owned();
            if let Some(query) = parsed.query() {
                out.push('?');
                out.push_str(query);
            }
            if let Some(fragment) = parsed.fragment() {
                out.push('#');
                out.push_str(fragment);
            }
            out
        },
    )
}

fn response_base(response: &Response) -> Result<Url, SourceError> {
    Url::parse(&response.url)
        .map_err(|error| SourceError::Other(format!("invalid url {}: {error}", response.url)))
}

fn header_value<'a>(response: &'a Response, name: &str) -> Option<&'a str> {
    response
        .headers
        .iter()
        .find(|(header, _)| header.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.as_str())
}

fn query_param(base: &str, relative: &str, name: &str) -> Option<String> {
    let base = Url::parse(base).ok()?;
    let resolved = base.join(relative.trim()).ok()?;
    resolved
        .query_pairs()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.into_owned())
}

fn series_to_manga(card: ElementRef<'_>, base: &Url) -> Result<SManga, SourceError> {
    let link_sel = selector("a")?;
    let title_sel = selector(".series-title")?;
    let cover_sel = selector(".cover-image")?;
    let link = card
        .select(&link_sel)
        .next()
        .ok_or_else(|| SourceError::Other("missing series link".to_owned()))?;
    let title = card
        .select(&title_sel)
        .next()
        .ok_or_else(|| SourceError::Other("missing series title".to_owned()))?;
    Ok(SManga {
        url: strip_domain(&abs_url(base, link, "href")),
        title: Some(jsoup_text(title)),
        thumbnail_url: card
            .select(&cover_sel)
            .next()
            .map(|image| abs_url(base, image, "src")),
        ..SManga::default()
    })
}

fn parse_series(doc: &Html, response_url: &str) -> Result<Vec<SManga>, SourceError> {
    let base = Url::parse(response_url)
        .map_err(|error| SourceError::Other(format!("invalid url {response_url}: {error}")))?;
    let card_sel = selector("section.series-contents")?;
    doc.select(&card_sel)
        .map(|card| series_to_manga(card, &base))
        .collect()
}

fn genre_value(state: i32) -> Result<Option<&'static str>, SourceError> {
    let index = usize::try_from(state)
        .ok()
        .filter(|index| *index < GENRES.len())
        .ok_or_else(|| SourceError::Other(format!("genre index out of range: {state}")))?;
    Ok(Some(
        GENRES
            .get(index)
            .ok_or_else(|| SourceError::Other("invalid GENRES index".to_owned()))?
            .1,
    ))
}

fn parse_details(doc: &Html, base: &Url) -> Result<SManga, SourceError> {
    let title_sel = selector(".series-title")?;
    let author_sel = selector(".user-name")?;
    let description_sel = selector(".series-description")?;
    let category_sel = selector(".series-category")?;
    let cover_sel = selector(".cover-image")?;
    let title = doc
        .select(&title_sel)
        .next()
        .ok_or_else(|| SourceError::Other("missing series title".to_owned()))?;
    let categories: Vec<String> = doc.select(&category_sel).map(jsoup_text).collect();
    Ok(SManga {
        title: Some(jsoup_text(title)),
        author: doc.select(&author_sel).next().map(jsoup_text),
        description: doc.select(&description_sel).next().map(jsoup_text),
        genre: Some(categories.join(", ")),
        thumbnail_url: doc
            .select(&cover_sel)
            .next()
            .map(|image| abs_url(base, image, "src")),
        ..SManga::default()
    })
}

fn parse_chapters(doc: &Html, base: &Url) -> Result<Vec<SChapter>, SourceError> {
    let item_sel = selector("#episode-list > li")?;
    let link_sel = selector("a.episode-content")?;
    let title_sel = selector(".episode-title")?;
    let mut chapters = Vec::new();
    for item in doc.select(&item_sel) {
        let link = item
            .select(&link_sel)
            .next()
            .ok_or_else(|| SourceError::Other("missing episode link".to_owned()))?;
        let title = item
            .select(&title_sel)
            .next()
            .ok_or_else(|| SourceError::Other("missing episode title".to_owned()))?;
        chapters.push(SChapter {
            url: strip_domain(&abs_url(base, link, "href")),
            name: jsoup_text(title),
            ..SChapter::default()
        });
    }
    chapters.reverse();
    Ok(chapters)
}

#[async_trait]
impl Source for JumpRookie {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![Filter::Select {
            name: "Genres".to_owned(),
            values: GENRES
                .iter()
                .map(|(label, _)| (*label).to_owned())
                .collect(),
            default: 0,
        }])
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
        self.get_series_list(page, None).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let mut url = Url::parse(&format!("{BASE_URL}/categories/general/recent"))
            .map_err(|error| SourceError::Other(error.to_string()))?;
        url.query_pairs_mut().append_pair("page", &page.to_string());
        let response = self
            .net
            .send(Self::desktop_get(url.as_str()))
            .await?
            .success()?;
        let doc = Html::parse_document(&response.text());
        let next_sel = selector(".button-next")?;
        let has_next_page = doc.select(&next_sel).next().is_some();
        let mangas = parse_series(&doc, &response.url)?;
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if !query.is_empty() {
            let mut url = Url::parse(&format!("{BASE_URL}/search"))
                .map_err(|error| SourceError::Other(error.to_string()))?;
            url.query_pairs_mut().append_pair("query", query);
            let response = self.net.send(Request::get(url.as_str())).await?.success()?;
            let doc = Html::parse_document(&response.text());
            let list_sel = selector("#search-series section.series-contents")?;
            let base = response_base(&response)?;
            let mangas = doc
                .select(&list_sel)
                .map(|card| series_to_manga(card, &base))
                .collect::<Result<Vec<_>, _>>()?;
            return Ok(MangasPage {
                mangas,
                has_next_page: false,
            });
        }
        let state = filters
            .iter()
            .find(|change| change.position == 0)
            .and_then(|change| change.select_state)
            .unwrap_or(0);
        let genre = genre_value(state)?;
        self.get_series_list(page, genre).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let response = self
            .net
            .send(Request::get(format!("{BASE_URL}{}", manga.url)))
            .await?
            .success()?;
        let base = response_base(&response)?;
        let doc = Html::parse_document(&response.text());
        let mut details = parse_details(&doc, &base)?;
        details.initialized = true;
        let chapters = parse_chapters(&doc, &base)?;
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
        let manga_url = manga.map(|manga| format!("{BASE_URL}{}", manga.url));
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let response = self
            .net
            .send(Request::get(format!("{BASE_URL}{}", chapter.url)))
            .await?
            .success()?;
        let base = response_base(&response)?;
        let doc = Html::parse_document(&response.text());
        let image_sel = selector(".js-page-image")?;
        Ok(doc
            .select(&image_sel)
            .enumerate()
            .map(|(index, element)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(abs_url(&base, element, "src")),
                music_key: None,
            })
            .collect())
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url
            .clone()
            .filter(|url| !url.is_empty())
            .ok_or(SourceError::Unsupported)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_next_page_key_from_the_link_header() {
        assert_eq!(
            query_param(
                BASE_URL,
                "/api/media/series_list?type=popular&key=38.325053229240602%3A5578366928873938270",
                "key"
            )
            .as_deref(),
            Some("38.325053229240602:5578366928873938270")
        );
        assert_eq!(
            query_param(BASE_URL, "/api/media/series_list?type=popular", "key"),
            None
        );
    }

    #[test]
    fn maps_filter_states_to_category_ids() {
        assert_eq!(genre_value(0).unwrap(), Some(""));
        assert_eq!(genre_value(1).unwrap(), Some("1"));
        assert_eq!(genre_value(5).unwrap(), Some("6"));
        assert_eq!(genre_value(7).unwrap(), Some("8"));
        assert!(genre_value(8).is_err());
        assert!(genre_value(-1).is_err());
    }

    #[test]
    fn collapses_ascii_whitespace_but_keeps_ideographic_spaces() {
        assert_eq!(normalise_whitespace("  a\u{3000}b  c "), "a\u{3000}b c");
        assert_eq!(normalise_whitespace("x\u{A0} y"), "x y");
    }

    #[test]
    fn builds_the_series_list_url() {
        let mut url = Url::parse(&format!("{BASE_URL}/api/media/series_list")).unwrap();
        url.query_pairs_mut()
            .append_pair("type", "popular")
            .append_pair("category", "3");
        assert_eq!(
            url.as_str(),
            "https://rookie.shonenjump.com/api/media/series_list?type=popular&category=3"
        );
    }
}
