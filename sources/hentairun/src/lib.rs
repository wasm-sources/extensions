mod html;
mod markdown;
mod nextjs;

#[cfg(target_arch = "wasm32")]
mod wasm;

use std::collections::HashSet;
use std::fmt::Write as _;
use std::sync::Arc;

use async_trait::async_trait;
use ext_common::api::{
    Fetched, Filter, FilterChange, MangaUpdate, MangasPage, Page, PrefValue, Preference, SChapter,
    SManga, Source, SourceError, SourceInfo, UpdateStrategy,
};
use ext_common::{Net, Request};
use scraper::{ElementRef, Html};
use tokio::sync::mpsc::Sender;
use url::Url;

use crate::html::{abs_url, base_url, own_text, select, strip_domain, text, unescape_entities};
use crate::markdown::Description;
use crate::nextjs::Reader;

pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

const BASE_URL: &str = "https://hentairun.com";
const SORT_OPTIONS: &[(&str, &str); 4] = &[
    ("Latest", "latest"),
    ("Popular", "popular"),
    ("Top rated", "top-rated"),
    ("Downloaded", "downloaded"),
];
const POPULAR_SORT: usize = 1;
const CATEGORY_OPTIONS: &[(&str, &str)] = &[
    ("Manga", "manga"),
    ("Doujinshi", "doujinshi"),
    ("Western", "western"),
    ("Image Set", "image-set"),
    ("Artist CG", "artist-cg"),
    ("Game CG", "game-cg"),
];

pub struct HentaiRun {
    info: SourceInfo,
    lang: String,
    net: Net,
}

impl HentaiRun {
    #[must_use]
    pub fn new(lang: &str, net: Net, _now: Clock) -> Self {
        let id = match lang {
            "de" => 7_487_426_144_577_306_142,
            "en" => 5_266_493_292_534_665_911,
            "es" => 8_517_078_676_033_618_783,
            "fr" => 9_149_817_790_355_195_719,
            "ja" => 6_553_195_431_457_750_531,
            "ko" => 2_919_841_486_625_717_275,
            "ru" => 1_581_884_304_186_912_792,
            _ => 259_315_509_458_611_963,
        };
        Self {
            info: SourceInfo {
                id,
                name: "HentaiRun".to_owned(),
                lang: lang.to_owned(),
                supports_latest: true,
                is_configurable: false,
                display_name: format!("HentaiRun ({})", lang.to_uppercase()),
                base_url: Some(BASE_URL.to_owned()),
                home_url: Some(BASE_URL.to_owned()),
            },
            lang: lang.to_owned(),
            net,
        }
    }

    fn base(&self) -> &str {
        self.info.base_url.as_deref().unwrap_or(BASE_URL)
    }

    fn host(&self) -> &str {
        self.base()
            .split("://")
            .nth(1)
            .and_then(|rest| rest.split('/').next())
            .unwrap_or_default()
    }

    fn site_language(&self) -> Option<&'static str> {
        match self.lang.as_str() {
            "en" => Some("english"),
            "ja" => Some("japanese"),
            "es" => Some("spanish"),
            "fr" => Some("french"),
            "ko" => Some("korean"),
            "de" => Some("german"),
            "ru" => Some("russian"),
            _ => None,
        }
    }

    async fn get_doc(&self, url: &str) -> Result<(Html, Url), SourceError> {
        let response = self.net.send(Request::get(url)).await?.success()?;
        let document = Html::parse_document(&response.text());
        let base = base_url(&document, &response.url)?;
        Ok((document, base))
    }

    fn search_url(&self, page: i32, query: &str, sort: &str, categories: &str) -> String {
        let mut query_string: Vec<(String, String)> = Vec::new();
        let trimmed = query.trim().to_lowercase();
        if !trimmed.is_empty() {
            query_string.push(("q".to_owned(), trimmed));
        }
        query_string.push(("sort".to_owned(), sort.to_owned()));
        if !categories.is_empty() {
            query_string.push(("categories".to_owned(), categories.to_owned()));
        }
        if let Some(language) = self.site_language() {
            query_string.push(("langs".to_owned(), language.to_owned()));
        }
        if page > 1 {
            query_string.push(("page".to_owned(), page.to_string()));
        }
        let encoded = query_string
            .iter()
            .map(|(key, value)| format!("{key}={}", encode_query_component(value)))
            .collect::<Vec<_>>()
            .join("&");
        format!("{}/search/?{encoded}", self.base())
    }

    fn manga_url(manga: &SManga) -> String {
        format!("{BASE_URL}{}", manga.url)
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

fn info(document: &Html, heading: &str) -> Result<Vec<String>, SourceError> {
    let spans = select("span")?;
    let mut values: Vec<String> = Vec::new();
    for span in document.select(&spans) {
        if text(span) != heading {
            continue;
        }
        let Some(parent) = span.parent().and_then(ElementRef::wrap) else {
            continue;
        };
        for group in parent.children().filter_map(ElementRef::wrap) {
            if group.value().name() != "div" {
                continue;
            }
            for link in group.children().filter_map(ElementRef::wrap) {
                if link.value().name() != "a" {
                    continue;
                }
                let Some(first) = link.children().find_map(ElementRef::wrap) else {
                    continue;
                };
                if first.value().name() == "span" {
                    values.push(text(first));
                }
            }
        }
    }
    let mut seen = HashSet::new();
    values.retain(|value| seen.insert(value.clone()));
    Ok(values)
}

fn joined(values: &[String]) -> Option<String> {
    if values.is_empty() {
        None
    } else {
        Some(values.join(", "))
    }
}

fn pages_field(document: &Html) -> Result<String, SourceError> {
    let spans = select("span")?;
    let mut values: Vec<String> = Vec::new();
    for span in document.select(&spans) {
        if !own_text(span).to_lowercase().contains("pages:") {
            continue;
        }
        if let Some(next) = span
            .next_siblings()
            .find_map(scraper::ElementRef::wrap)
            .filter(|sibling| sibling.value().name() == "span")
        {
            values.push(text(next));
        }
    }
    Ok(values.join(" "))
}

fn to_manga(document: &Html, base: &Url, path: &str) -> Result<SManga, SourceError> {
    let Some(title) = document.select(&select("h1")?).next() else {
        return Err(SourceError::Other("missing title".to_owned()));
    };
    let thumbnail_url = document
        .select(&select("a[href^=\"/view/\"] img")?)
        .next()
        .and_then(|image| abs_url(base, image, "src"));
    let artists = info(document, "Artists")?;
    let groups = info(document, "Groups")?;
    let author = if artists.is_empty() {
        joined(&groups)
    } else {
        joined(&artists)
    };
    let mut description = Description::default();
    description.field("Parodies", &info(document, "Parodies")?);
    description.field("Characters", &info(document, "Characters")?);
    description.field("Groups", &groups);
    description.field("Languages", &info(document, "Languages")?);
    description.field("Category", &info(document, "Category")?);
    description.field("Pages", &[pages_field(document)?]);
    Ok(SManga {
        url: path.to_owned(),
        title: Some(text(title)),
        thumbnail_url,
        artist: joined(&artists),
        author,
        genre: joined(&info(document, "Tags")?),
        extra_info: [
            ("Parodies", Some(info(document, "Parodies")?.join(", "))),
            ("Characters", Some(info(document, "Characters")?.join(", "))),
            ("Groups", Some(info(document, "Groups")?.join(", "))),
            ("Pages", Some(pages_field(document)?)),
            ("Languages", Some(info(document, "Languages")?.join(", "))),
            ("Category", Some(info(document, "Category")?.join(", "))),
        ]
        .into_iter()
        .filter_map(|(label, value)| {
            value
                .filter(|v| !v.trim().is_empty())
                .map(|value| ext_common::api::ExtraInfo {
                    label: label.into(),
                    value,
                })
        })
        .collect(),
        description: description.build(),
        status: 2,
        update_strategy: UpdateStrategy::OnlyFetchOnce,
        ..SManga::default()
    })
}

#[async_trait]
impl Source for HentaiRun {
    fn info(&self) -> &SourceInfo {
        &self.info
    }

    async fn filters(&self) -> Result<Vec<Filter>, SourceError> {
        Ok(vec![
            Filter::Select {
                name: "Sort by".to_owned(),
                values: SORT_OPTIONS
                    .iter()
                    .map(|(label, _)| (*label).to_owned())
                    .collect(),
                default: 0,
            },
            Filter::Group {
                name: "Categories".to_owned(),
                filters: CATEGORY_OPTIONS
                    .iter()
                    .map(|(label, _)| Filter::CheckBox {
                        name: (*label).to_owned(),
                        default: false,
                    })
                    .collect(),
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
        let sort = SORT_OPTIONS
            .get(POPULAR_SORT)
            .ok_or_else(|| SourceError::Other("invalid SORT_OPTIONS index".to_owned()))?
            .1;
        self.fetch_list(&self.search_url(page, "", sort, "")).await
    }

    async fn latest(&self, page: i32) -> Result<MangasPage, SourceError> {
        let sort = SORT_OPTIONS[0].1;
        self.fetch_list(&self.search_url(page, "", sort, "")).await
    }

    async fn search(
        &self,
        page: i32,
        query: &str,
        filters: &[FilterChange],
    ) -> Result<MangasPage, SourceError> {
        let sort = filters
            .iter()
            .find(|change| change.position == 0)
            .and_then(|change| change.select_state)
            .and_then(|state| usize::try_from(state).ok())
            .and_then(|index| SORT_OPTIONS.get(index))
            .map_or(SORT_OPTIONS[0].1, |(_, value)| *value);
        let mut categories = vec![false; CATEGORY_OPTIONS.len()];
        for change in filters.iter().filter(|change| change.position == 1) {
            if let Some(child) = change.group_change.as_deref()
                && let Some(on) = child.check_box_state
                && let Ok(index) = usize::try_from(child.position)
                && let Some(slot) = categories.get_mut(index)
            {
                *slot = on;
            }
        }
        let checked = CATEGORY_OPTIONS
            .iter()
            .zip(&categories)
            .filter(|(_, on)| **on)
            .map(|((_, value), _)| *value)
            .collect::<Vec<_>>()
            .join(",");
        self.fetch_list(&self.search_url(page, query, sort, &checked))
            .await
    }

    async fn manga_update(
        &self,
        manga: SManga,
        _chapters: Vec<SChapter>,
        _fetch_details: bool,
        _fetch_chapters: bool,
    ) -> Result<MangaUpdate, SourceError> {
        let (document, base) = self.get_doc(&Self::manga_url(&manga)).await?;
        let id = manga
            .url
            .split_once("/gallery/")
            .map_or(manga.url.as_str(), |(_, rest)| rest)
            .split('/')
            .next()
            .unwrap_or_default();
        let groups = info(&document, "Groups")?;
        let chapter = SChapter {
            url: format!("/view/{id}/1/"),
            name: "Chapter".to_owned(),
            scanlator: joined(&groups),
            ..SChapter::default()
        };
        let mut details = to_manga(&document, &base, &manga.url)?;
        if self.lang == "all" {
            details.language = ext_common::metadata::to_manga_language(
                info(&document, "Languages")?.iter().filter_map(|v| {
                    match v.to_lowercase().as_str() {
                        "english" => Some("en"),
                        "japanese" => Some("ja"),
                        "spanish" => Some("es"),
                        "french" => Some("fr"),
                        "korean" => Some("ko"),
                        "german" => Some("de"),
                        "russian" => Some("ru"),
                        "chinese" => Some("zh"),
                        "portuguese" => Some("pt"),
                        "italian" => Some("it"),
                        _ => None,
                    }
                }),
            );
        }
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
        let manga_url = manga.map(Self::manga_url);
        let chapter_urls = chapters
            .iter()
            .map(|chapter| Some(format!("{BASE_URL}{}", chapter.url)))
            .collect();
        Ok((manga_url, chapter_urls))
    }

    async fn page_list(&self, chapter: &SChapter) -> Result<Vec<Page>, SourceError> {
        let (document, _base) = self.get_doc(&format!("{BASE_URL}{}", chapter.url)).await?;
        let reader = nextjs::extract_reader(&document)
            .ok_or_else(|| SourceError::Other("missing reader data".to_owned()))?;
        let urls = reader_urls(&reader, self.host());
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

    async fn image_url(&self, page: &Page) -> Result<String, SourceError> {
        page.image_url.clone().ok_or(SourceError::Unsupported)
    }

    async fn fetch_image(
        &self,
        page: &Page,
        progress: Option<Sender<i32>>,
    ) -> Result<Fetched, SourceError> {
        let url = page
            .image_url
            .clone()
            .ok_or_else(|| SourceError::Other("missing image url".to_owned()))?;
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

impl HentaiRun {
    async fn fetch_list(&self, url: &str) -> Result<MangasPage, SourceError> {
        let (document, base) = self.get_doc(url).await?;
        let links = select("a[aria-label][href^=\"/gallery/\"]")?;
        let images = select("img")?;
        let mut mangas = Vec::new();
        for link in document.select(&links) {
            let Some(href) = abs_url(&base, link, "href") else {
                continue;
            };
            let title = link.attr("aria-label").map_or_default(unescape_entities);
            mangas.push(SManga {
                url: strip_domain(&href),
                title: Some(title),
                thumbnail_url: link
                    .select(&images)
                    .next()
                    .and_then(|image| abs_url(&base, image, "src")),
                ..SManga::default()
            });
        }
        Ok(MangasPage {
            mangas,
            has_next_page: has_next(&document)?,
        })
    }
}

fn encode_query_component(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~!$'()*+,;:@/?".contains(&byte) {
            out.push(char::from(byte));
        } else {
            let _formatted = write!(out, "%{byte:02X}");
        }
    }
    out
}

fn reader_urls(reader: &Reader, host: &str) -> Vec<String> {
    reader
        .pages
        .iter()
        .map(|page| {
            format!(
                "https://m{}.{}/{}/{}/{}.{}",
                reader.server, host, reader.img_dir, reader.gallery_id, page.page, page.ext
            )
        })
        .collect()
}

fn has_next(document: &Html) -> Result<bool, SourceError> {
    let links = select("a, button")?;
    Ok(document
        .select(&links)
        .any(|element| text(element) == "Next ›"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source(lang: &str) -> HentaiRun {
        HentaiRun::new(lang, Net::Tape(std::path::PathBuf::new()), Arc::new(|| 0))
    }

    #[test]
    fn search_urls_keep_the_parameter_order() {
        let source = source("en");
        assert_eq!(
            source.search_url(2, " Love ", "popular", "manga,doujinshi"),
            "https://hentairun.com/search/?q=love&sort=popular&categories=manga,doujinshi&langs=english&page=2"
        );
        let all = source_with("all");
        assert_eq!(
            all.search_url(1, "", "latest", ""),
            "https://hentairun.com/search/?sort=latest"
        );
    }

    fn source_with(lang: &str) -> HentaiRun {
        HentaiRun::new(lang, Net::Tape(std::path::PathBuf::new()), Arc::new(|| 0))
    }

    #[test]
    fn reader_urls_use_the_image_server() {
        let reader = Reader {
            gallery_id: "abc".to_owned(),
            img_dir: "032".to_owned(),
            server: 11,
            pages: vec![crate::nextjs::ReaderPage {
                page: 2,
                ext: "webp".to_owned(),
            }],
        };
        assert_eq!(
            reader_urls(&reader, "hentairun.com"),
            vec!["https://m11.hentairun.com/032/abc/2.webp".to_owned()]
        );
    }
}
