mod filters;

#[cfg(target_arch = "wasm32")]
mod wasm;

use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html, Selector};
use serde_json::Map;
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::filters::{
    LATEST_DEFAULT_SORT_BY_STATE, LATEST_REQUEST_TYPE, POPULAR_DEFAULT_SORT_BY_STATE,
    SEARCH_REQUEST_TYPE, SORT_BY, filter_list, latest_type, popular_type, search_type,
    sort_by_state, sort_order, text_searches,
};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://multporn.net";
const SOURCE_ID: i64 = 1_483_013_328_567_191_791;
const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/81.0.4044.122 Safari/537.36";
const CONTENT_TYPE: &str = "application/x-www-form-urlencoded; charset=UTF-8";
const MANGA_SELECTOR: &str = ".masonry-item";
const NEXT_PAGE_SELECTOR: &str = ".pager-next a";
const AUTHOR_FIELDS: &[&str] = &[
    "field-name-field-author",
    "field-name-field-authors-gr",
    "field-name-field-img-group",
    "field-name-field-hentai-img-group",
    "field-name-field-rule-63-section",
];

pub struct Multporn {
    info: SourceInfo,
    net: Net,
    _now: Clock,
}

impl Multporn {
    #[must_use]
    pub fn new(lang: &str, net: Net, now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "Multporn".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("Multporn ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
            _now: now,
        }
    }

    fn request(url: String) -> Request {
        Request::get(url)
            .header("User-Agent", USER_AGENT)
            .header("Content-Type", CONTENT_TYPE)
    }

    async fn get_doc(&self, url: String) -> Result<Html, SourceError> {
        Ok(self.get_page(url).await?.0)
    }

    async fn get_page(&self, url: String) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Self::request(url)).await?.success()?;
        let base = doc_base_url(&response.url)?;
        Ok((parse_page(&response.text()), base))
    }

    async fn get_optional_doc(&self, url: String) -> Result<Option<Html>, SourceError> {
        let response = self.net.send(Self::request(url)).await?;
        if response.code != 200 {
            return Ok(None);
        }
        Ok(Some(parse_page(&response.text())))
    }

    async fn fetch_to_file(&self, url: &str) -> Result<Fetched, SourceError> {
        Ok(self
            .net
            .send(Self::request(url.to_owned()))
            .await?
            .success()?
            .into_fetched())
    }

    async fn fetch_manga_list(&self, url: String) -> Result<MangasPage, SourceError> {
        let doc = self.get_doc(url).await?;
        mangas_from_document(&doc)
    }

    async fn fetch_text_search(
        &self,
        page: i32,
        searches: &[(&str, Vec<String>)],
    ) -> Result<MangasPage, SourceError> {
        let mut mangas: Vec<SManga> = Vec::new();
        let mut has_next_page = false;
        for (uri, queries) in searches {
            for query in queries {
                let url = format!("{BASE_URL}/{uri}/{query}?page=0,{page}");
                let Some(doc) = self.get_optional_doc(url).await? else {
                    continue;
                };
                let next_sel = parse_selector(NEXT_PAGE_SELECTOR)?;
                if doc.select(&next_sel).next().is_some() {
                    has_next_page = true;
                }
                for manga in text_search_mangas(&doc)? {
                    if !mangas.iter().any(|known| known.url == manga.url) {
                        mangas.push(manga);
                    }
                }
            }
        }
        Ok(MangasPage {
            mangas,
            has_next_page,
        })
    }
}

fn parse_page(body: &str) -> Html {
    Html::parse_document(&body.replace("<noscript>", "").replace("</noscript>", ""))
}

fn parse_selector(css: &str) -> Result<Selector, SourceError> {
    Selector::parse(css)
        .map_err(|error| SourceError::Other(format!("invalid selector {css}: {error}")))
}

fn jsoup_text(el: ElementRef<'_>) -> String {
    let raw: String = el.text().collect();
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn doc_base_url(response_url: &str) -> Result<Url, SourceError> {
    Url::parse(response_url)
        .map_err(|error| SourceError::Other(format!("invalid url {response_url}: {error}")))
}

fn abs_url(base: &Url, el: ElementRef<'_>, attr: &str) -> String {
    match el.attr(attr).map(str::trim) {
        Some(value) if !value.is_empty() => base.join(value).map_or_default(Into::into),
        _ => String::new(),
    }
}

fn elements_attr_abs<'a>(
    base: &Url,
    elements: impl Iterator<Item = ElementRef<'a>>,
    attr: &str,
) -> String {
    elements
        .map(|el| abs_url(base, el, attr))
        .find(|value| !value.is_empty())
        .unwrap_or_default()
}

fn elements_text<'a>(elements: impl Iterator<Item = ElementRef<'a>>) -> String {
    elements
        .map(jsoup_text)
        .filter(|text| !text.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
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

fn manga_from_element(el: ElementRef<'_>, base: &Url) -> Result<SManga, SourceError> {
    let link_sel = parse_selector(".views-field-title a")?;
    let title_sel = parse_selector(".views-field-title")?;
    let img_sel = parse_selector("img")?;
    let url = strip_domain(&elements_attr_abs(base, el.select(&link_sel), "href"));
    let title = elements_text(el.select(&title_sel));
    let thumbnail = elements_attr_abs(base, el.select(&img_sel), "src");
    Ok(SManga {
        url,
        title: Some(title),
        thumbnail_url: Some(thumbnail),
        artist: None,
        author: None,
        description: None,
        genre: None,
        status: 0,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: false,
        memo: Map::new(),
        ..Default::default()
    })
}

fn mangas_from_document(doc: &Html) -> Result<MangasPage, SourceError> {
    let base = doc_base_url(BASE_URL)?;
    let item_sel = parse_selector(MANGA_SELECTOR)?;
    let next_sel = parse_selector(NEXT_PAGE_SELECTOR)?;
    let mut mangas = Vec::new();
    for element in doc.select(&item_sel) {
        mangas.push(manga_from_element(element, &base)?);
    }
    Ok(MangasPage {
        mangas,
        has_next_page: doc.select(&next_sel).next().is_some(),
    })
}

fn text_search_mangas(doc: &Html) -> Result<Vec<SManga>, SourceError> {
    let base = doc_base_url(BASE_URL)?;
    let content_sel = parse_selector("#content .col-1, #content .col-2")?;
    let mut mangas = Vec::new();
    for element in doc.select(&content_sel) {
        if !jsoup_text(element).to_lowercase().contains("views:") {
            continue;
        }
        mangas.push(manga_from_element(element, &base)?);
    }
    Ok(mangas)
}

fn info_values(doc: &Html, key: &str) -> Result<Vec<String>, SourceError> {
    let field_sel = parse_selector(".field")?;
    let label_sel = parse_selector(".field-label")?;
    let links_sel = parse_selector(".links a")?;
    let needle = format!("{}:", key.to_lowercase());
    let mut values = Vec::new();
    for field in doc.select(&field_sel) {
        let matched = field
            .select(&label_sel)
            .any(|label| jsoup_text(label).to_lowercase().contains(&needle));
        if !matched {
            continue;
        }
        for link in field.select(&links_sel) {
            values.push(jsoup_text(link));
        }
    }
    Ok(values)
}

fn unlabelled_authors(doc: &Html) -> Result<Vec<String>, SourceError> {
    let mut authors = Vec::new();
    for class in AUTHOR_FIELDS {
        let sel = parse_selector(&format!(".{class} a"))?;
        for link in doc.select(&sel) {
            authors.push(jsoup_text(link));
        }
    }
    Ok(authors)
}

fn distinct(values: Vec<String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for value in values {
        if !out.contains(&value) {
            out.push(value);
        }
    }
    out
}

fn parse_details(manga: &SManga, doc: &Html) -> Result<SManga, SourceError> {
    let title_sel = parse_selector("h1#page-title")?;
    let image_sel = parse_selector(".jb-image img")?;
    let title = Some(doc.select(&title_sel).next().map_or_default(jsoup_text));
    let sections = info_values(doc, "Section")?;
    let characters = info_values(doc, "Characters")?;
    let tags = info_values(doc, "Tags")?;
    let authors = info_values(doc, "Author")?;
    let artists = distinct(
        authors
            .iter()
            .cloned()
            .chain(unlabelled_authors(doc)?)
            .collect(),
    )
    .join(", ");
    let genre = distinct(
        tags.into_iter()
            .chain(sections.iter().cloned())
            .chain(characters.iter().cloned())
            .collect(),
    )
    .join(", ");
    let status = if sections.iter().any(|section| section == "Ongoings") {
        1
    } else {
        2
    };
    let page_count = doc.select(&image_sel).count();
    let mut parts: Vec<String> = Vec::new();
    for (key, values) in [("Section", &sections), ("Characters", &characters)] {
        if values.is_empty() {
            continue;
        }
        parts.push(format!("{key}:\n{}", values.join(", ")));
    }
    parts.push(format!("Pages:\n{page_count}"));
    Ok(SManga {
        url: manga.url.clone(),
        title,
        thumbnail_url: manga.thumbnail_url.clone(),
        artist: Some(artists.clone()),
        author: Some(artists),
        description: Some(parts.join("\n\n")),
        genre: Some(genre),
        status,
        update_strategy: UpdateStrategy::AlwaysUpdate,
        initialized: true,
        memo: Map::new(),
        ..Default::default()
    })
}

fn encode(part: &str) -> String {
    use std::fmt::Write as _;

    let mut out = String::new();
    for byte in part.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                out.push(char::from(byte));
            }
            _ => {
                let _formatted = write!(out, "%{byte:02X}");
            }
        }
    }
    out
}

fn popular_url(page: i32, sort_by: &str, sort_order: &str, manga_type: &str) -> String {
    format!(
        "{BASE_URL}/best?page={page}&sort_by={sort_by}&sort_order={sort_order}&type={manga_type}"
    )
}

fn latest_url(page: i32, sort_by: &str, sort_order: &str, manga_type: &str) -> String {
    format!(
        "{BASE_URL}/new?page={page}&sort_by={sort_by}&sort_order={sort_order}&type={manga_type}"
    )
}

fn search_url(page: i32, query: &str, sort_by: &str, manga_type: &str) -> String {
    format!(
        "{BASE_URL}/search?page={page}&search_api_views_fulltext={}&sort_by={sort_by}&type={manga_type}",
        encode(query)
    )
}

#[async_trait]
impl Source for Multporn {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(filter_list(POPULAR_DEFAULT_SORT_BY_STATE))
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
        let sort_by = SORT_BY
            .get(POPULAR_DEFAULT_SORT_BY_STATE)
            .ok_or_else(|| SourceError::Other("invalid SORT_BY index".to_owned()))?
            .2;
        let url = popular_url(page - 1, sort_by, "DESC", "1");
        self.fetch_manga_list(url).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let sort_by = SORT_BY
            .get(LATEST_DEFAULT_SORT_BY_STATE)
            .ok_or_else(|| SourceError::Other("invalid SORT_BY index".to_owned()))?
            .2;
        let url = latest_url(page - 1, sort_by, "DESC", "1");
        self.fetch_manga_list(url).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        changes: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let list_page = page - 1;
        let sort_state = sort_by_state(changes);
        let request_type = SORT_BY
            .get(sort_state)
            .ok_or_else(|| SourceError::Other("invalid SORT_BY index".to_owned()))?
            .0;
        let searches = text_searches(changes);
        if !searches.is_empty() {
            return self.fetch_text_search(list_page, &searches).await;
        }
        if !query.is_empty() || request_type == SEARCH_REQUEST_TYPE {
            return self
                .fetch_manga_list(search_url(
                    list_page - 1,
                    query,
                    SORT_BY
                        .get(sort_state)
                        .ok_or_else(|| SourceError::Other("invalid SORT_BY index".to_owned()))?
                        .2,
                    search_type(changes),
                ))
                .await;
        }
        if request_type == LATEST_REQUEST_TYPE {
            return self
                .fetch_manga_list(latest_url(
                    list_page,
                    SORT_BY
                        .get(sort_state)
                        .ok_or_else(|| SourceError::Other("invalid SORT_BY index".to_owned()))?
                        .2,
                    sort_order(changes),
                    latest_type(changes),
                ))
                .await;
        }
        self.fetch_manga_list(popular_url(
            list_page,
            SORT_BY
                .get(sort_state)
                .ok_or_else(|| SourceError::Other("invalid SORT_BY index".to_owned()))?
                .2,
            sort_order(changes),
            popular_type(changes),
        ))
        .await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let mut details = if fetch_details {
            let doc = self.get_doc(format!("{}{}", BASE_URL, manga.url)).await?;
            parse_details(&manga, &doc)?
        } else {
            manga.clone()
        };
        details.initialized = true;
        let chapters = vec![SChapter {
            url: manga.url.clone(),
            name: "Chapter".to_owned(),
            chapter_number: 1.0,
            scanlator: None,
            date_upload: 0,
            memo: Map::new(),
            ..Default::default()
        }];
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
        let (doc, base) = self.get_page(format!("{BASE_URL}{}", chapter.url)).await?;
        let image_sel = parse_selector(".jb-image img")?;
        Ok(doc
            .select(&image_sel)
            .enumerate()
            .map(|(index, image)| Page {
                index: i32::try_from(index).unwrap_or(i32::MAX),
                url: String::new(),
                image_url: Some(
                    abs_url(&base, image, "src")
                        .replace("/styles/juicebox_2k/public", "")
                        .split('?')
                        .next()
                        .unwrap_or("")
                        .to_owned(),
                ),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn info_matches_the_extension() {
        let source = Multporn::new("en", Net::Tape("unused".into()), Arc::new(|| 0));
        assert_eq!(source.info().id, SOURCE_ID);
        assert_eq!(source.info().display_name, "Multporn (EN)");
    }

    #[test]
    fn list_urls_page_from_zero() {
        assert_eq!(
            popular_url(0, "totalcount_1", "DESC", "1"),
            "https://multporn.net/best?page=0&sort_by=totalcount_1&sort_order=DESC&type=1"
        );
        assert_eq!(
            latest_url(0, "created", "DESC", "1"),
            "https://multporn.net/new?page=0&sort_by=created&sort_order=DESC&type=1"
        );
        assert_eq!(
            popular_url(0, "daycount", "DESC", "1"),
            "https://multporn.net/best?page=0&sort_by=daycount&sort_order=DESC&type=1"
        );
        assert_eq!(
            search_url(-1, "", "search_api_relevance", "1"),
            "https://multporn.net/search?page=-1&search_api_views_fulltext=&sort_by=search_api_relevance&type=1"
        );
    }

    #[test]
    fn urls_keep_the_query() {
        assert_eq!(
            strip_domain("https://multporn.net/comics/a?r=4"),
            "/comics/a?r=4"
        );
        assert_eq!(strip_domain("/comics/a"), "/comics/a");
    }
}
