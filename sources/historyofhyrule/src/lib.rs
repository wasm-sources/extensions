#[cfg(target_arch = "wasm32")]
mod wasm;

mod html;
mod markdown;
mod pages;

use std::collections::HashSet;
use std::sync::{Arc, LazyLock};

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use regex::Regex;
use scraper::{ElementRef, Html};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::html::{
    abs_url, closest, doc_base_url, fields, jsoup_text, next_element_sibling, parse_selector,
    path_segments,
};
use crate::markdown::MarkdownBuilder;
use crate::pages::page_files;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://historyofhyrule.com";
const SOURCE_ID: i64 = 1_995_287_596_306_677_267;

const CATEGORIES: &[(&str, &str)] = &[
    ("Manga", "manga"),
    ("Doujinshi", "doujinshi"),
    ("Comics", "comics"),
    ("4koma", "4koma"),
    ("Novels & Books", "book"),
    ("Zines", "zines"),
    ("Guides", "guide"),
    ("Misc", "misc"),
];

static VERSION_HEADING: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?s)^(?:The|An)\s+(.+?)[!.]*$").ok());
static LANGUAGE_LINK: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?:in|for the) ([A-Z][a-z]+)").ok());
static AUTHOR_LABEL: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^(?:Artist or Circle|Artist|Author|Circle)\b").ok());

pub struct HistoryOfHyrule {
    info: SourceInfo,
    net: Net,
}

impl HistoryOfHyrule {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        Self {
            info: SourceInfo {
                id: SOURCE_ID,
                name: "History of Hyrule".to_owned(),
                lang: lang.to_owned(),
                supports_latest: false,
                is_configurable: false,
                display_name: format!("History of Hyrule ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            net,
        }
    }

    async fn get_doc(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let doc = Html::parse_document(&response.text());
        let base = doc_base_url(&doc, &response.url)?;
        Ok((doc, base))
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}{}", manga.url)
    }

    fn chapter_url(chapter: &SChapter) -> String {
        format!("{BASE_URL}{}", chapter.url)
    }

    async fn get_category(&self, category: &str) -> Result<Vec<SManga>, SourceError> {
        let (doc, base) = self
            .get_doc(&format!("{BASE_URL}/publications/{category}_index.php"))
            .await?;
        let p_sel = parse_selector("p")?;
        let unobtained_sel = parse_selector("a[name=unobtained]")?;
        let mut unobtained_tables: Vec<ElementRef<'_>> = Vec::new();
        for paragraph in doc.select(&p_sel) {
            if paragraph.select(&unobtained_sel).next().is_some()
                && let Some(sibling) = next_element_sibling(paragraph)
                && sibling.value().name() == "table"
            {
                unobtained_tables.push(sibling);
            }
        }
        let link_sel = parse_selector("a")?;
        let thumb_sel = parse_selector("img[src*=\"thumb\"]")?;
        let img_sel = parse_selector("img")?;
        let mut mangas: Vec<SManga> = Vec::new();
        let mut seen = HashSet::new();
        for link in doc.select(&link_sel) {
            if inside_table(link, &unobtained_tables) || link.select(&thumb_sel).next().is_none() {
                continue;
            }
            let Some(folder) = publication_folder(&abs_url(&base, link, "href")) else {
                continue;
            };
            let Some(title) = closest(link, "tr")
                .and_then(next_element_sibling)
                .map(jsoup_text)
                .filter(|title| !title.is_empty())
            else {
                continue;
            };
            let url = format!("/publications/{folder}/");
            if seen.insert(url.clone()) {
                mangas.push(SManga {
                    url,
                    title: Some(title),
                    thumbnail_url: link
                        .select(&img_sel)
                        .next()
                        .map(|img| abs_url(&base, img, "src")),
                    ..SManga::default()
                });
            }
        }
        Ok(mangas)
    }
}

fn inside_table(el: ElementRef<'_>, tables: &[ElementRef<'_>]) -> bool {
    let same = |candidate: ElementRef<'_>| tables.iter().any(|table| table.id() == candidate.id());
    same(el)
        || el
            .ancestors()
            .filter_map(ElementRef::wrap)
            .any(|ancestor| ancestor.value().name() == "table" && same(ancestor))
}

fn publication_folder(link: &str) -> Option<String> {
    let url = Url::parse(link).ok()?;
    let segments = path_segments(&url);
    let page = segments.get(2);
    let host = Url::parse(BASE_URL).ok()?.host_str()?.to_owned();
    let is_publication = url.host_str() == Some(host.as_str())
        && (2..=3).contains(&segments.len())
        && segments
            .first()
            .is_some_and(|first| first == "publications")
        && !segments.get(1)?.contains('.')
        && page.is_none_or(|page| page.is_empty() || has_html_extension(page));
    if is_publication {
        Some(segments.get(1)?.clone())
    } else {
        None
    }
}

fn has_html_extension(page: &str) -> bool {
    std::path::Path::new(page)
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("html"))
}

fn version_heading(text: &str) -> String {
    VERSION_HEADING.as_ref().map_or_else(
        || text.to_owned(),
        |re| {
            re.captures(text)
                .and_then(|caps| caps.get(1))
                .map_or_else(|| text.to_owned(), |m| m.as_str().to_owned())
        },
    )
}

fn parse_details(
    doc: &Html,
    base: &Url,
    url: &str,
    version: Option<&str>,
) -> Result<SManga, SourceError> {
    let field_sel = parse_selector("#info p, #contrib p")?;
    let cover_sel = parse_selector("img[src^=\"pages/\"]")?;
    let all_fields: Vec<(String, String)> = doc.select(&field_sel).flat_map(fields).collect();
    let title = all_fields
        .iter()
        .find(|(label, _)| label == "Title")
        .map(|(_, value)| value.clone())
        .ok_or_else(|| SourceError::Other("missing title field".to_owned()))?;
    let author = all_fields
        .iter()
        .find(|(label, _)| AUTHOR_LABEL.as_ref().is_some_and(|re| re.is_match(label)))
        .map(|(_, value)| value.clone());
    let mut builder = MarkdownBuilder::default().info(version);
    let mut extra_info = Vec::new();
    for (label, value) in &all_fields {
        if label == "Title" || AUTHOR_LABEL.as_ref().is_some_and(|re| re.is_match(label)) {
            continue;
        }
        extra_info.push(ext_common::api::ExtraInfo {
            label: label.clone(),
            value: value.clone(),
        });
        builder = builder.field(label, value);
    }
    Ok(SManga {
        url: url.to_owned(),
        title: Some(title),
        author,
        thumbnail_url: doc
            .select(&cover_sel)
            .next()
            .map(|img| abs_url(base, img, "src")),
        description: builder.build(),
        extra_info,
        status: 2,
        update_strategy: UpdateStrategy::OnlyFetchOnce,
        initialized: true,
        ..SManga::default()
    })
}

fn parse_chapters(doc: &Html, base: &Url, manga: &SManga, version: Option<&str>) -> Vec<SChapter> {
    let mut chapters = vec![SChapter {
        url: manga.url.clone(),
        name: version.unwrap_or("Chapter").to_owned(),
        ..SChapter::default()
    }];
    let Ok(link_sel) = parse_selector("a") else {
        return chapters;
    };
    let Ok(flag_sel) = parse_selector("img[src*=\"/extras/flags/\"]") else {
        return chapters;
    };
    for link in doc.select(&link_sel) {
        if link.select(&flag_sel).next().is_none() {
            continue;
        }
        let Some(folder) = publication_folder(&abs_url(base, link, "href")) else {
            continue;
        };
        let text = closest(link, "p").map_or_else(|| jsoup_text(link), jsoup_text);
        let Some(language) = LANGUAGE_LINK
            .as_ref()
            .and_then(|re| re.captures(&text))
            .and_then(|caps| caps.get(1))
            .map(|m| m.as_str().to_owned())
        else {
            continue;
        };
        chapters.push(SChapter {
            url: format!("/publications/{folder}/"),
            name: format!("{language} Language Version"),
            ..SChapter::default()
        });
    }
    let mut seen = HashSet::new();
    chapters.retain(|chapter| seen.insert(chapter.url.clone()));
    chapters
}

impl HistoryOfHyrule {
    fn category_selection(filters: &[FilterChange]) -> Option<String> {
        filters.iter().find_map(|change| {
            if change.position != 0 {
                return None;
            }
            let state = usize::try_from(change.select_state?).ok()?;
            CATEGORIES
                .get(state.wrapping_sub(1))
                .map(|(_, slug)| (*slug).to_owned())
        })
    }

    async fn search_categories(
        &self,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let selected = Self::category_selection(filters);
        let categories: Vec<&str> = selected.as_deref().map_or_else(
            || CATEGORIES.iter().map(|(_, slug)| *slug).collect(),
            |slug| vec![slug],
        );
        let needle = query.trim().to_lowercase();
        let mut mangas = Vec::new();
        let mut seen = HashSet::new();
        for category in categories {
            for manga in self.get_category(category).await? {
                if seen.insert(manga.url.clone()) {
                    mangas.push(manga);
                }
            }
        }
        if !needle.is_empty() {
            mangas.retain(|manga| {
                manga
                    .title
                    .as_deref()
                    .is_some_and(|title| title.to_lowercase().contains(&needle))
            });
        }
        Ok(MangasPage {
            mangas,
            has_next_page: false,
        })
    }
}

#[async_trait]
impl Source for HistoryOfHyrule {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![Filter::Select {
            name: "Category".to_owned(),
            values: std::iter::once("All".to_owned())
                .chain(CATEGORIES.iter().map(|(label, _)| (*label).to_owned()))
                .collect(),
            default: 0,
        }])
    }

    async fn set_preference(
        &self,
        _position: usize,
        _value: PrefValue,
    ) -> Result<Vec<Preference>, SourceError> {
        Ok(Vec::new())
    }

    async fn popular(&self, _page: i32) -> Result<MangasPage, SourceError> {
        self.search_categories("", &[]).await
    }

    async fn latest(&self, _page: i32) -> Result<MangasPage, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn search(
        &self,
        _page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        self.search_categories(query, filters).await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let manga_url = Self::manga_url(&manga);
        let index_url = Url::parse(&manga_url)
            .map_err(|error| SourceError::Other(format!("invalid manga url {manga_url}: {error}")))?
            .join("index.html")
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let (doc, base) = self.get_doc(index_url.as_str()).await?;
        let field_sel = parse_selector("#info p strong")?;
        let version = doc
            .select(&field_sel)
            .find(|el| jsoup_text(*el).to_lowercase().contains("version"))
            .map(|el| version_heading(&jsoup_text(el)));
        let details = parse_details(&doc, &base, &manga.url, version.as_deref())?;
        let chapters = parse_chapters(&doc, &base, &manga, version.as_deref());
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
        let manga_url = manga.map(Self::manga_url);
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(Self::chapter_url(chapter)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let chapter_url = Self::chapter_url(chapter);
        let pages_url = Url::parse(&chapter_url)
            .map_err(|error| {
                SourceError::Other(format!("invalid chapter url {chapter_url}: {error}"))
            })?
            .join("pages/")
            .map_err(|error| SourceError::Other(error.to_string()))?;
        let (doc, _) = self.get_doc(pages_url.as_str()).await?;
        let href_sel = parse_selector("a[href]")?;
        let files: Vec<String> = doc
            .select(&href_sel)
            .map(|link| link.attr("href").unwrap_or("").to_owned())
            .collect();
        page_files(&files)
            .into_iter()
            .enumerate()
            .map(|(index, file)| {
                let image_url = pages_url
                    .join(&file)
                    .map_err(|error| SourceError::Other(error.to_string()))?;
                Ok(Page {
                    index: i32::try_from(index).unwrap_or(i32::MAX),
                    url: String::new(),
                    image_url: Some(image_url.to_string()),
                    music_key: None,
                })
            })
            .collect()
    }

    async fn image_url(&self, _page: &Page) -> Result<String, SourceError> {
        Err(SourceError::Unsupported)
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = page
            .image_url
            .clone()
            .ok_or_else(|| SourceError::Other("missing image URL".to_owned()))?;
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

    #[test]
    fn publication_folder_accepts_a_folder_and_a_page() {
        assert_eq!(
            publication_folder("https://historyofhyrule.com/publications/manga_loz_en/"),
            Some("manga_loz_en".to_owned())
        );
        assert_eq!(
            publication_folder("https://historyofhyrule.com/publications/manga_loz/index.html"),
            Some("manga_loz".to_owned())
        );
    }

    #[test]
    fn publication_folder_rejects_other_hosts_and_lists() {
        assert_eq!(
            publication_folder("https://example.com/publications/manga_loz/"),
            None
        );
        assert_eq!(
            publication_folder("https://historyofhyrule.com/publications/manga_index.php"),
            None
        );
    }

    #[test]
    fn version_heading_strips_the_leading_article() {
        assert_eq!(
            version_heading("The English Language Version!"),
            "English Language Version"
        );
        assert_eq!(
            version_heading("English Language Version"),
            "English Language Version"
        );
    }
}
