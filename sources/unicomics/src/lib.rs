mod html;

use std::collections::HashSet;
use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo,
};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::{ElementRef, Html};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::html::{
    abs_url, attr, child_all, child_first, path_of, select_all, select_first, text, text_or,
};

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://unicomics.ru";
const PATH_PUBLISHERS: &str = "/comics/publishers";
const PATH_EVENTS: &str = "/comics/events";
const PREF_HINT: &str = "Нажмите «Сбросить», чтобы загрузить фильтры";

static QUERY_TOKEN_REGEX: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"[\p{L}\p{N}]+").ok());
static CHAPTER_NUMBER_REGEX: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"№\s*(\d+(?:\.\d+)?)").ok());
static PAGINATOR_REGEX: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(r#"new Paginator\(['"].*?['"],\s*(\d+),\s*\d+,\s*\d+,\s*['"](.*?)['"]\)"#).ok()
});

pub struct UniComics {
    info: SourceInfo,
    net: Net,
}

impl UniComics {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        let id = if lang == "ru" {
            6_859_623_422_196_397_486
        } else {
            0
        };
        Self {
            info: SourceInfo {
                id,
                name: "UniComics".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("UniComics ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn get_doc(&self, url: String) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base =
            Url::parse(&response.url).map_err(|error| SourceError::Other(error.to_string()))?;
        Ok((doc, base))
    }

    async fn grid_page(&self, url: String) -> Result<MangasPage, SourceError> {
        let (doc, base) = self.get_doc(url).await?;
        grid_page(&doc, &base)
    }

    async fn search_by_map(&self, query: &str) -> Result<MangasPage, SourceError> {
        let tokens: Vec<String> = QUERY_TOKEN_REGEX.as_ref().map_or_default(|regex| {
            regex
                .find_iter(&query.to_lowercase())
                .map(|found| found.as_str().to_owned())
                .collect()
        });
        if tokens.is_empty() {
            return Ok(empty_page());
        }
        let (doc, base) = self.get_doc(format!("{BASE_URL}/map")).await?;
        let mut seen = HashSet::new();
        let mut mangas = Vec::new();
        for link in select_all(&doc, r#"a[href^="/comics/series/"]"#)? {
            let href = attr(link, "href");
            let title = text(link);
            if title.is_empty() {
                continue;
            }
            let title_lower = title.to_lowercase();
            let href_lower = href.to_lowercase();
            if !tokens
                .iter()
                .all(|token| title_lower.contains(token) || href_lower.contains(token))
            {
                continue;
            }
            let url = path_of(&base, &href);
            if !seen.insert(url.clone()) {
                continue;
            }
            mangas.push(SManga {
                url,
                title: Some(title),
                ..SManga::default()
            });
        }
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn events(&self, page: i32) -> Result<MangasPage, SourceError> {
        if page > 1 {
            return Ok(empty_page());
        }
        let (doc, base) = self.get_doc(format!("{BASE_URL}{PATH_EVENTS}")).await?;
        let mut mangas = Vec::new();
        for card in select_all(&doc, ".events-grid .event-card, .list_events")? {
            let Some(link) = child_first(card, "a")? else {
                continue;
            };
            let url = abs_url(&base, link, "href");
            if url.is_empty() {
                continue;
            }
            let card_title = child_first(card, ".comic-title-ru, .event-title")?.map(text);
            let title = card_title.filter(|title| !title.is_empty()).or_else(|| {
                let link_text = text(link);
                (!link_text.is_empty()).then_some(link_text)
            });
            let Some(title) = title else {
                continue;
            };
            let thumbnail = child_first(card, "img")?.map(|image| abs_url(&base, image, "src"));
            mangas.push(SManga {
                url: path_of(&base, &url),
                title: Some(title),
                thumbnail_url: thumbnail,
                ..SManga::default()
            });
        }
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }

    async fn publishers(&self) -> Result<Vec<String>, SourceError> {
        let (doc, _) = self.get_doc(format!("{BASE_URL}{PATH_PUBLISHERS}")).await?;
        let mut publishers = Vec::new();
        for link in select_all(&doc, ".publishers-card > a:first-child")? {
            let slug = attr(link, "href");
            publishers.push(slug.rsplit('/').next().unwrap_or_default().to_owned());
        }
        Ok(publishers)
    }

    async fn publisher_page(&self, page: i32, state: i32) -> Result<MangasPage, SourceError> {
        let publishers = self.publishers().await?;
        let index = usize::try_from(state).unwrap_or(usize::MAX);
        let Some(slug) = publishers.get(index) else {
            return Err(SourceError::Other(
                "publisher index out of range".to_owned(),
            ));
        };
        self.grid_page(format!("{BASE_URL}{PATH_PUBLISHERS}/{slug}/page/{page}"))
            .await
    }

    async fn chapters_of(&self, manga: &SManga) -> Result<Vec<SChapter>, SourceError> {
        let (mut chapters, page_urls) = {
            let (doc, base) = self.get_doc(format!("{BASE_URL}{}", manga.url)).await?;
            if select_first(&doc, ".issue-info-grid")?.is_some() {
                return Ok(vec![issue_chapter(&doc, manga)]);
            }
            let mut chapters = Vec::new();
            for card in select_all(&doc, ".comics-grid .comic-card")? {
                chapters.push(chapter_from(card, &base));
            }
            let page_urls: Vec<String> = select_all(&doc, "select.mobilePageSelector option")?
                .into_iter()
                .map(|option| abs_url(&base, option, "value"))
                .filter(|url| !url.is_empty())
                .skip(1)
                .collect();
            (chapters, page_urls)
        };
        for page_url in page_urls {
            let (page, page_base) = self.get_doc(page_url).await?;
            for card in select_all(&page, ".comics-grid .comic-card")? {
                chapters.push(chapter_from(card, &page_base));
            }
        }
        let mut chapters: Vec<SChapter> = chapters.into_iter().rev().collect();
        for chapter in &mut chapters {
            if chapter.name == manga.title.as_deref().unwrap_or_default() {
                chapter.name.insert(0, '\u{200b}');
            }
        }
        Ok(chapters)
    }

    async fn details(&self, manga: &SManga) -> Result<SManga, SourceError> {
        let (doc, base) = self.get_doc(format!("{BASE_URL}{}", manga.url)).await?;
        manga_details(&doc, &base)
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

fn empty_page() -> MangasPage {
    MangasPage {
        mangas: Vec::new(),
        has_next_page: false,
    }
}

fn grid_page(doc: &Html, base: &Url) -> Result<MangasPage, SourceError> {
    let mangas = select_all(doc, ".comics-grid .comic-card")?
        .into_iter()
        .filter_map(|card| popular_manga(card, base))
        .collect();
    let has_next_page =
        select_first(doc, "select.mobilePageSelector option[selected] ~ option")?.is_some();
    Ok(MangasPage {
        mangas,
        has_next_page,
    })
}

fn popular_manga(card: ElementRef<'_>, base: &Url) -> Option<SManga> {
    let title_link = child_first(card, ".comic-title-link")
        .ok()
        .flatten()
        .or_else(|| child_first(card, "a").ok().flatten())?;
    let url = abs_url(base, title_link, "href");
    if url.is_empty() {
        return None;
    }
    let ru_title = child_first(card, ".comic-title-ru")
        .ok()
        .flatten()
        .map(text)
        .filter(|title| !title.is_empty());
    let en_title = child_first(card, ".comic-title-en")
        .ok()
        .flatten()
        .map(text)
        .filter(|title| !title.is_empty());
    let link_text = text(title_link);
    let title = ru_title
        .or(en_title)
        .or_else(|| (!link_text.is_empty()).then_some(link_text))?;
    let thumbnail = child_first(card, ".comic-image-link img, img")
        .ok()
        .flatten()
        .map(|image| abs_url(base, image, "src"));
    Some(SManga {
        url: path_of(base, &url),
        title: Some(title),
        thumbnail_url: thumbnail,
        ..SManga::default()
    })
}

fn info_map(
    labels: &[ElementRef<'_>],
    values: &[ElementRef<'_>],
) -> std::collections::HashMap<String, String> {
    labels
        .iter()
        .enumerate()
        .map(|(index, label)| {
            let key = text(*label).trim_end_matches(':').to_owned();
            let value = values
                .get(index)
                .map_or_else(String::new, |value| text(*value));
            (key, value)
        })
        .collect()
}

fn manga_details(doc: &Html, base: &Url) -> Result<SManga, SourceError> {
    let mut manga = SManga::default();
    if select_first(doc, ".issue-info-grid")?.is_some() {
        manga.title = Some(text_or(select_first(doc, ".issue-info h1")?, ""));
        manga.thumbnail_url =
            select_first(doc, ".issue-cover img")?.map(|image| abs_url(base, image, "src"));
        let labels = select_all(doc, ".issue-info-grid .issue-info-label")?;
        let values = select_all(doc, ".issue-info-grid .issue-info-value")?;
        manga.author = info_map(&labels, &values).remove("Издательство");
    } else {
        let title_ru = select_first(doc, ".series-main h1")?.map(text);
        let title_en = select_first(doc, ".series-main h2")?.map(text);
        manga.title = Some(title_ru.or_else(|| title_en.clone()).unwrap_or_default());
        manga.thumbnail_url = select_first(doc, ".cover-series img, .cover-series-mobile img")?
            .map(|image| abs_url(base, image, "src"));
        let labels = select_all(doc, ".series-info-grid .label")?;
        let values = select_all(doc, ".series-info-grid .value")?;
        manga.author = info_map(&labels, &values).remove("Издательство");
        let mut description = String::new();
        manga.alt_titles = title_en.iter().cloned().collect();
        if let Some(title_en) = title_en.filter(|title| !title.is_empty()) {
            description.push_str(&title_en);
            description.push_str("\n\n");
        }
        if let Some(element) = select_first(doc, ".series-description")? {
            description.push_str(&text(element));
        }
        manga.description = Some(description);
    }
    manga.initialized = true;
    Ok(manga)
}

fn chapter_number(name: &str) -> Option<f64> {
    CHAPTER_NUMBER_REGEX
        .as_ref()
        .and_then(|regex| regex.captures(name))
        .and_then(|captures| captures.get(1))
        .and_then(|number| number.as_str().parse().ok())
}

fn chapter_from(card: ElementRef<'_>, base: &Url) -> SChapter {
    let read_url = child_all(card, ".buttons-grid a")
        .ok()
        .unwrap_or_default()
        .into_iter()
        .find(|link| text(*link).contains("Читать"))
        .map(|link| abs_url(base, link, "href"))
        .filter(|url| !url.is_empty())
        .or_else(|| {
            child_first(card, ".comic-title-link")
                .ok()
                .flatten()
                .map(|link| abs_url(base, link, "href"))
        })
        .unwrap_or_default();
    let ru_title = child_first(card, ".comic-title-ru")
        .ok()
        .flatten()
        .map_or_else(String::new, text);
    let en_title = child_first(card, ".comic-title-en")
        .ok()
        .flatten()
        .map_or_else(String::new, text);
    let name = if ru_title.is_empty() {
        en_title
    } else {
        ru_title
    };
    SChapter {
        url: path_of(base, &read_url),
        number: chapter_number(&name).map(ext_common::metadata::chapter_number_string),
        #[expect(
            clippy::as_conversions,
            clippy::cast_possible_truncation,
            reason = "Only the legacy chapter_number field requires f32"
        )]
        chapter_number: chapter_number(&name).map_or(-1.0, |v| v as f32),
        name,
        ..SChapter::default()
    }
}

fn issue_chapter(doc: &Html, manga: &SManga) -> SChapter {
    let name = select_first(doc, ".issue-info h1")
        .ok()
        .flatten()
        .map_or_else(|| "Глава".to_owned(), text);
    let url = select_first(doc, ".btn-read-online-issues")
        .ok()
        .flatten()
        .map(|button| attr(button, "href"))
        .filter(|href| !href.is_empty())
        .unwrap_or_else(|| manga.url.clone());
    SChapter {
        url: if url.starts_with("http") {
            Url::parse(&url).map_or_else(
                |_| url.clone(),
                |url| {
                    let mut path = url.path().to_owned();
                    if let Some(query) = url.query() {
                        path.push('?');
                        path.push_str(query);
                    }
                    path
                },
            )
        } else {
            url
        },
        number: chapter_number(&name).map(ext_common::metadata::chapter_number_string),
        #[expect(
            clippy::as_conversions,
            clippy::cast_possible_truncation,
            reason = "Only the legacy chapter_number field requires f32"
        )]
        chapter_number: chapter_number(&name).map_or(-1.0, |v| v as f32),
        name,
        ..SChapter::default()
    }
}

fn selected_state(filters: &[FilterChange], position: i32) -> i32 {
    filters
        .iter()
        .rev()
        .find(|change| change.position == position)
        .and_then(|change| change.select_state)
        .unwrap_or(0)
}

#[async_trait]
impl Source for UniComics {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Select {
                name: "События (только)".to_owned(),
                values: vec!["Нет".to_owned(), "в комиксах".to_owned()],
                default: 0,
            },
            Filter::Separator {
                name: String::new(),
            },
            Filter::Header {
                name: PREF_HINT.to_owned(),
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
        self.grid_page(format!("{BASE_URL}/comics/series/page/{page}"))
            .await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        self.grid_page(format!("{BASE_URL}/comics/online/page/{page}"))
            .await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        if !query.is_empty() {
            return self.search_by_map(query).await;
        }
        let publisher = selected_state(filters, 0);
        if publisher > 0 {
            return self.publisher_page(page, publisher).await;
        }
        if selected_state(filters, 1) > 0 {
            return self.events(page).await;
        }
        self.popular(page).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        chapters: Vec<SChapter>,
        fetch_details: bool,
        fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let mut details = if fetch_details {
            self.details(&manga).await?
        } else {
            manga.clone()
        };
        let chapters = if fetch_chapters {
            self.chapters_of(&manga).await?
        } else {
            chapters
        };
        details.initialized = true;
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
        let (doc, base) = self.get_doc(format!("{BASE_URL}{}", chapter.url)).await?;
        let options = select_all(&doc, "select.mobilePageSelector option")?;
        if !options.is_empty() {
            return Ok(options
                .into_iter()
                .enumerate()
                .map(|(index, option)| Page {
                    index: i32::try_from(index).unwrap_or(i32::MAX),
                    url: abs_url(&base, option, "value"),
                    image_url: None,
                    music_key: None,
                })
                .collect());
        }
        let html = doc.root_element().html();
        if let Some(captures) = PAGINATOR_REGEX
            .as_ref()
            .and_then(|regex| regex.captures(&html))
        {
            let total = captures
                .get(1)
                .and_then(|value| value.as_str().parse::<i32>().ok())
                .unwrap_or(1);
            let base_path = captures.get(2).map_or("", |value| value.as_str());
            return Ok((1..=total)
                .enumerate()
                .map(|(index, page)| Page {
                    index: i32::try_from(index).unwrap_or(i32::MAX),
                    url: format!("{BASE_URL}{base_path}{page}"),
                    image_url: None,
                    music_key: None,
                })
                .collect());
        }
        Ok(vec![Page {
            index: 0,
            url: base.to_string(),
            image_url: None,
            music_key: None,
        }])
    }

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        let (doc, base) = self.get_doc(page.url.clone()).await?;
        Ok(select_first(&doc, ".image_online, #b_image, #image")?
            .map_or_else(String::new, |image| abs_url(&base, image, "src")))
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
    fn chapter_numbers_come_from_the_marker() {
        assert_eq!(chapter_number("Выпуск № 12.5"), Some(12.5));
        assert_eq!(chapter_number("Выпуск №12"), Some(12.0));
        assert_eq!(chapter_number("One shot"), None);
    }

    #[test]
    fn paginator_script_is_parsed() {
        let html = r#"new Paginator("paginator1", 105, 20, 1, "/comics/online/x/");"#;
        let captures = PAGINATOR_REGEX
            .as_ref()
            .and_then(|regex| regex.captures(html))
            .unwrap();
        assert_eq!(&captures[1], "105");
        assert_eq!(&captures[2], "/comics/online/x/");
    }
}

#[cfg(target_arch = "wasm32")]
mod wasm;
